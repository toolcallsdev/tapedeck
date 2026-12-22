"""The one place that asks the Backrooms for anything social: friends, shared playlists and jams across servers.

Everything here speaks for the owner account, whose link is the only one a server may keep. `HttpWire` is the real
adapter; the tests use an in-memory Backrooms with the same methods. A Backrooms that is too old answers 404 or 405
for these paths (a share or jam that is gone answers 410), so "not there yet" and "over" never look alike.
"""
import hashlib
import logging
import re
import time

import requests

from .. import http_pool
from ..backrooms import _label as label
from ..models import Unreachable
from ..service import Conflict
from ..store import OWNER, Store
from . import db

logger = logging.getLogger("tapedeck")

SONGS_MAX = 500
_CODE = re.compile(r"[A-Za-z0-9_-]{1,64}")


class NotLinked(Conflict):
    def __init__(self):
        super().__init__("Connect the Backrooms first")


class Unsupported(Unreachable):
    def __init__(self):
        super().__init__("The Backrooms doesn't support this yet")


class NoAnswer(Unreachable):
    def __init__(self):
        super().__init__("The Backrooms didn't answer. Try again in a moment")


class Gone(LookupError):
    """The share or jam is over, or was never there."""


class HttpWire:
    @property
    def username(self) -> str | None:
        link = Store(account=OWNER).backrooms()
        return link["username"] if link else None

    @property
    def marker(self) -> str | None:
        """Changes with the link, so what a new link has to send again is noticed. Says nothing about the token."""
        link = Store(account=OWNER).backrooms()
        return hashlib.sha256(link["token"].encode()).hexdigest()[:16] if link else None

    def _ask(self, method: str, path: str, body: dict | None = None, params: dict | None = None) -> dict:
        link = Store(account=OWNER).backrooms()
        if not link:
            raise NotLinked
        try:
            r = http_pool.thread_session("backrooms").request(
                method, f"{link['base']}/api/integrations/{path}", json=body, params=params, timeout=6,
                allow_redirects=False, headers={"Authorization": f"Bearer {link['token']}"})
        except requests.RequestException as e:
            raise NoAnswer from e
        if r.status_code == 401:  # disconnected or paired again elsewhere: a dead token is no link
            store = Store(account=OWNER)
            if store.backrooms() == link:  # unless the Mac handed over a new one while we asked
                if link["paused"]:  # without a link there is no pause
                    db.restart_sharing(db.open_store(OWNER), time.time())
                store.set_backrooms(None)
            raise NotLinked
        if r.status_code in (404, 405):
            raise Unsupported
        if r.status_code == 410:
            raise Gone
        if r.status_code == 403:
            raise PermissionError("The Backrooms says you can't open this")
        if r.status_code == 409:  # only a new shared list gets this answer
            raise Conflict("You share as many playlists there as the Backrooms keeps. Stop sharing one first")
        try:
            data = r.json()
        except ValueError as e:
            raise NoAnswer from e
        if not 200 <= r.status_code < 300 or not isinstance(data, dict):
            logger.warning("backrooms answered %s for %s", r.status_code, path.split("/")[0])
            raise NoAnswer
        return data

    def friends(self) -> dict:
        """{"serverNowMs", "friends": [{"username", "activity", "last"}]}"""
        return self._ask("GET", "friends")

    def ticket(self, username: str, session: str) -> dict:
        """{"token", "origin"}: leave to follow one friend's session live."""
        return self._ask("POST", "ticket", {"hostUsername": username, "sessionId": session})

    def put_share(self, ref: str, title: str, songs: list[dict], friends: list[str] | None) -> dict:
        """Send (or send again) a copy of a list. {"code", "url", "friends"}: the same code each time for one `ref`, and
        who of `friends` can open it (the ones who are still contacts; PermissionError when none is)."""
        return self._ask("PUT", "shares", {"ref": ref, "title": title, "songs": songs, "friends": friends})

    def drop_share(self, ref: str) -> None:
        self._ask("DELETE", "shares", params={"ref": ref})

    def shares(self) -> list[dict]:
        """Lists friends picked me for: [{"code", "title", "from", "count", "cover"}]"""
        return self._ask("GET", "shares")["shares"]

    def share(self, code: str) -> dict:
        """{"title", "from", "songs"}"""
        return self._ask("GET", f"shares/{_safe(code)}")

    def open_jam(self, state: dict, code: str | None = None) -> dict:
        """{"code", "url"}. With `code`: open it again under its old code, after the Backrooms restarted."""
        return self._ask("POST", "jams", {"state": state} | ({"code": code} if code else {}))

    def sync_jam(self, code: str, state: dict | None, after: int) -> dict:
        """Leave the state (None: unchanged) and collect what guests did after `after`:
        {"actions": [{"seq", "username", "action"}], "people": [usernames heard from lately]}"""
        return self._ask("PUT", f"jams/{_safe(code)}", {"state": state, "after": after})

    def read_jam(self, code: str, rev: int) -> dict:
        """{"state" (None when it is still `rev`), "ageMs" (of the state), "hostAgeMs"}"""
        return self._ask("GET", f"jams/{_safe(code)}", params={"rev": rev})

    def send_jam(self, code: str, action: dict) -> None:
        self._ask("POST", f"jams/{_safe(code)}", {"action": {k: v for k, v in action.items() if v is not None}})

    def close_jam(self, code: str) -> None:
        self._ask("DELETE", f"jams/{_safe(code)}")


def _safe(code: str) -> str:
    """A code someone pasted goes into an address that is asked with the owner's token: it must stay one part of it."""
    if not _CODE.fullmatch(code):
        raise Gone
    return code


def song_out(track: dict) -> dict:
    """A song as it may leave this server: what it is, never whose it is, in text the Backrooms takes."""
    return {"itemId": track["video_id"], "title": label(track["title"]) or "Unknown",
            "artists": [name for a in (track.get("artists") or [])[:10] if (name := label(a))], "album": label(track.get("album")),
            "durationMs": int(track["duration"] * 1000) if track.get("duration") else None}


def song_in(s: dict) -> dict:
    """The Track for a song that came through the Backrooms. The cover is YouTube's own picture of it."""
    return {"video_id": s["itemId"], "title": s["title"], "artists": s.get("artists") or [], "album": s.get("album"),
            "duration": s["durationMs"] // 1000 if s.get("durationMs") else None,
            "cover": f"https://i.ytimg.com/vi/{s['itemId']}/hqdefault.jpg"}
