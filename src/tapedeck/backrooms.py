"""Backrooms "Listening to…" for a whole account, not one device.

Backrooms keeps one Tapedeck link per person. The Mac app pairs it and hands this server a copy
(PUT /api/backrooms), so every device that plays through this server shows in Backrooms too: the web
player on a phone through Listen Anywhere reports what plays with POST /api/backrooms/now. The server
checks the account's privacy rules, sends Backrooms only changes, and keeps a playing song alive
(Backrooms forgets activity 3 minutes after the last update), because a phone's page can sleep while
its audio plays on. The token never leaves this server: no route returns it.

A book or an episode of a podcast is told the same way, but only to a Backrooms that says it takes them right now: people choose
there who sees each kind, and the answer to every report names the kinds that anyone sees (`accepts`). Until then nothing about it
leaves this server. While it plays on, that is asked again, so a switch turned on or off there counts within a minute.
"""
import hashlib
import logging
import math
import os
import re
import threading
import time

import requests

from . import http_pool
from .service import BadRequest, Conflict, Deck
from .store import OWNER, Store, upkeep_thread

logger = logging.getLogger("tapedeck")

ORIGIN = "https://thebackrooms.app"
TOKEN = re.compile(r"\Abr_app_[0-9a-f-]{36}\.[\w-]{43}\Z", re.IGNORECASE)
USERNAME = re.compile(r"\A[a-z0-9_]{3,20}\Z")
VIDEO = re.compile(r"\A[A-Za-z0-9_-]{11}\Z")
UNSAFE = re.compile(r"[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\ufeff\ud800-\udfff]")
KEEPALIVE = 100.0  # seconds between updates while a song plays; Backrooms drops activity after 180
DRIFT_MS = 2000  # a reported position this far from the expected one is a seek
MAX_MS = 2147483647
KINDS = ("book", "podcast")  # what is told besides songs
ASK_AGAIN = 30.0  # seconds one answer about what the Backrooms take is good for: with 20 between two looks, less than a minute
QUIET = 600.0  # seconds a book is kept alive without a word from its player: it lasts for hours, and a phone can die in the middle

_lock = threading.Lock()  # guards _acct_locks and brief _seen mutations/snapshots; never held during I/O
_acct_locks: dict[str, threading.Lock] = {}
_seen: dict[str, dict] = {}  # account -> what this server last sent: {"id": None} after a clear, with a "body" for a book that waits
_accepts: dict[str, tuple[frozenset, float]] = {}  # token -> the kinds the Backrooms take, and when that was asked
_ORIG_REQUESTS_REQUEST = requests.request


def _acct_lock(account: str) -> threading.Lock:
    with _lock:
        lk = _acct_locks.get(account)
        if lk is None:
            lk = threading.Lock()
            _acct_locks[account] = lk
        return lk


def _set_seen(account: str, value: dict) -> None:
    with _lock:
        _seen[account] = value


def _pop_seen(account: str) -> None:
    with _lock:
        _seen.pop(account, None)


def _origin(base) -> str | None:
    if base in (ORIGIN, ORIGIN + "/"):
        return ORIGIN
    # Tests and local development only, like the Mac app's debug builds.
    dev = os.environ.get("TAPEDECK_BACKROOMS_DEV") == "1" and isinstance(base, str) \
        and re.fullmatch(r"http://(127\.0\.0\.1|localhost)(:\d{1,5})?/?", base)
    return base.rstrip("/") if dev else None


def _label(value) -> str | None:
    """Backrooms takes at most 180 UTF-16 units with no control, direction-override or half characters."""
    if not isinstance(value, str):
        return None
    out, left = [], 180
    for c in UNSAFE.sub("", value.strip()):
        n = 2 if ord(c) > 0xFFFF else 1
        if n > left:
            break
        left -= n
        out.append(c)
    return "".join(out).strip() or None


def _ms(value, name: str) -> int | None:
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or value < 0:
        raise ValueError(f"now.{name} must be milliseconds")
    return min(int(value), MAX_MS)


def _song(now) -> dict:
    if not isinstance(now, dict):
        raise ValueError("now must be an object or null")  # noqa: TRY004  (400 to the client)
    vid = now.get("video_id")
    if not isinstance(vid, str) or not VIDEO.fullmatch(vid):
        raise ValueError("now.video_id must be an 11-character video id")
    title = _label(now.get("title"))
    if not title:
        raise ValueError("now.title is required")
    paused = now.get("paused", False)
    if not isinstance(paused, bool):
        raise ValueError("now.paused must be true or false")  # noqa: TRY004  (400 to the client)
    duration = _ms(now.get("duration_ms"), "duration_ms") or None
    position = min(_ms(now.get("position_ms", 0), "position_ms") or 0, duration or MAX_MS)
    return {"kind": "listening", "itemId": vid, "title": title, "subtitle": _label(now.get("artist")),
            "detail": _label(now.get("album")), "positionMs": position, "durationMs": duration, "paused": paused}


def _book(book) -> dict:
    """What the Backrooms get of a book or an episode. Its id in the person's own library is not part of it."""
    if not isinstance(book, dict) or book.get("media") not in KINDS:
        raise ValueError("book.media must be book or podcast")
    title = _label(book.get("title"))
    if not title:
        raise ValueError("book.title is required")
    paused = book.get("paused", False)
    if not isinstance(paused, bool):
        raise ValueError("book.paused must be true or false")  # noqa: TRY004  (400 to the client)
    duration = _ms(book.get("duration_ms"), "duration_ms") or None
    position = min(_ms(book.get("position_ms", 0), "position_ms") or 0, duration or MAX_MS)
    return {"kind": "listening", "media": book["media"], "title": title, "subtitle": _label(book.get("author")),
            "detail": _label(book.get("chapter")) if book["media"] == "book" else None,
            "positionMs": position, "durationMs": duration, "paused": paused}


def playing(now, book=None) -> dict | None:
    """The song or the book a device says it plays, checked and as the Backrooms take it."""
    if now is not None and book is not None:
        raise ValueError("send now or book, not both")
    return _song(now) if now is not None else _book(book) if book is not None else None


def pace(book) -> float:
    """Seconds of it that go by in a second: a book can play faster, a song never does."""
    rate = book.get("rate", 1) if isinstance(book, dict) else 1
    if isinstance(rate, bool) or not isinstance(rate, (int, float)) or not 0.1 <= rate <= 10:
        raise ValueError("book.rate must be a number from 0.1 to 10")
    return float(rate)


def key(body: dict) -> str | tuple:
    """What tells one thing that plays from another. Another chapter counts: it is something new to tell."""
    return body.get("itemId") or (body["media"], body["title"], body["subtitle"], body["detail"])


def status(account: str) -> dict:
    link = Store(account=account).backrooms()
    return {"connected": bool(link), "username": link["username"] if link else None,
            "paused": bool(link and link["paused"]), "can_pause": True}


def adopt(account: str, data: dict) -> dict:
    """The Mac app's own Backrooms link, so every device on this account shares one connection."""
    base, token, username = _origin(data.get("base")), data.get("token"), data.get("username")
    paused = data.get("paused", False)
    if not base:
        raise ValueError(f"base must be {ORIGIN}")
    if not isinstance(token, str) or not TOKEN.fullmatch(token):
        raise ValueError("token is not a Backrooms app token")
    if not isinstance(username, str) or not USERNAME.fullmatch(username):
        raise ValueError("username is not a Backrooms username")
    if not isinstance(paused, bool):
        raise ValueError("paused must be true or false")  # noqa: TRY004  (400 to the client)
    link = {"base": base, "token": token, "username": username, "paused": paused}
    with _acct_lock(account):
        old = Store(account=account).backrooms()
        if not old or old["token"] != token:
            if _over(link):  # an app that hasn't noticed must not replace the link that took its place
                if old and paused and not old["paused"]:  # its Pause still counts: it tells the person that sharing is paused
                    _keep(account, {**old, "paused": True, "held": True})
                raise Conflict("This Backrooms link has ended. Connect again")
        elif old["paused"] and old.get("held") and not paused:
            link = {**link, "paused": True, "held": True}  # the Mac app starting with its saved link is nobody's Resume
        _keep(account, link)
    return status(account)


def _over(link: dict) -> bool:
    """Whether the Backrooms says this link has ended: it was disconnected, or another device connected since. Without an
    answer it counts as good."""
    try:
        return _send(link, "GET", path="friends") == 401
    except requests.RequestException:
        return False


def _keep(account: str, link: dict) -> None:
    """Store the link. Call holding the account's lock."""
    Store(account=account).set_backrooms(link)
    if link["paused"]:  # "Pause sharing" also takes down a song this server put up for a phone
        _clear(account, link)
    _pop_seen(account)


def _id(link: dict) -> str:
    """Which link it is, without giving its token away."""
    return hashlib.sha256(link["token"].encode()).hexdigest()


def pause(account: str, data: dict, linked: str | None = None) -> dict:
    """Pause or resume the link this server already holds, without its token. A pause made here is `held`: the app that
    has the token doesn't know of it, unless it is the one that asks. `linked` is the SHA-256 of the token an app has: one
    whose own link has ended asks too."""
    if set(data) != {"paused"} or not isinstance(data["paused"], bool):
        raise BadRequest("paused must be true or false")
    with _acct_lock(account):
        link = Store(account=account).backrooms()
        if not link:
            raise Conflict("This server is not connected to the Backrooms")
        own = linked == _id(link)
        # Saying "paused" again changes nothing: an old app does so at every start.
        held = data["paused"] and not own and (not link["paused"] or bool(link.get("held")))
        _keep(account, {**link, "paused": data["paused"], "held": held})
    return status(account)


def drop_person_links() -> int:
    """Only the owner account may keep a Backrooms link here: whoever runs the server can read what it stores.
    Links that people's accounts stored before that rule are removed at every start (none after the first). Their
    tokens stay valid in Backrooms, so each person's own desktop app keeps sharing."""
    removed = Store().drop_backrooms_except(OWNER)
    with _lock:
        for account in [a for a in _seen if a != OWNER]:
            _seen.pop(account, None)
    if removed:
        logger.info("Removed %d Backrooms link(s) that people's accounts had stored; only the owner's account keeps one now",
                    removed)
    return removed


def forget(account: str, end: bool = False, linked: str | None = None) -> dict:
    """Drop this server's copy of the link. `end` also ends the link itself, so the Mac app's own copy stops working
    too; `ended` in the answer says whether the Backrooms did that. `linked` (as in `pause`): only if it is that link."""
    with _acct_lock(account):
        link = Store(account=account).backrooms()
        if link and linked and linked != _id(link):
            return status(account)
        if link:  # while the server still can: the song a phone plays would stay up for minutes
            _clear(account, link)
        ended = not (end and link) or _end(link)
        Store(account=account).set_backrooms(None)
        _pop_seen(account)
    return {**status(account), "ended": ended} if end else status(account)


def _end(link: dict) -> bool:
    try:
        code = _send(link, "DELETE", path="pair")
    except requests.RequestException:
        return False
    return 200 <= code < 300 or code == 401  # 401: it was over already


def _private(account: str, video_id: str) -> bool:
    try:
        return Deck("owner", account=account).private_check(video_id)
    except Exception:  # a doubt is private: never share what we couldn't check
        logger.warning("backrooms privacy check failed", exc_info=True)
        return True


def _send(link: dict, method: str, body: dict | None = None, path: str = "activity") -> int:
    req = requests.request if requests.request is not _ORIG_REQUESTS_REQUEST else http_pool.thread_session("backrooms").request
    response = req(method, f"{link['base']}/api/integrations/{path}", json=body, timeout=4,
                   allow_redirects=False, headers={"Authorization": f"Bearer {link['token']}"})
    if hasattr(response, "__enter__") and hasattr(response, "__exit__"):
        with response:
            _hear(link, method, path, response)
            return response.status_code
    try:
        _hear(link, method, path, response)
        return response.status_code
    finally:
        close = getattr(response, "close", None)
        if callable(close):
            close()


def _hear(link: dict, method: str, path: str, response) -> None:
    """Every answer about what plays says what the Backrooms take. One from before books says nothing."""
    if path != "activity" or method == "DELETE" or response.status_code != 200:
        return
    try:
        kinds = response.json()["accepts"]
    except (ValueError, LookupError, TypeError):
        return
    if isinstance(kinds, list):
        _accepts[link["token"]] = (frozenset(k for k in KINDS if k in kinds), time.time())


def _takes(account: str, link: dict, media: str) -> bool:
    """Whether anyone in the Backrooms may see this kind right now. No answer, or a Backrooms from before books: no."""
    asked = time.time()  # when it is used, not when the device reported: that may have waited for its turn
    known = _accepts.get(link["token"])
    if not known or not 0 <= asked - known[1] < ASK_AGAIN:
        _accepts[link["token"]] = (frozenset(), asked)  # unless the answer says otherwise
        try:
            code = _send(link, "GET")
        except requests.RequestException:
            code = 0
        if code == 401:
            Store(account=account).set_backrooms(None)
            _pop_seen(account)
    return media in _accepts[link["token"]][0]


def _deliver(account: str, link: dict, method: str, body: dict | None) -> bool:
    """One change to Backrooms. A 401 means the link was revoked or replaced (the Mac app disconnected or
    paired again), so forget it rather than retry with a dead token."""
    try:
        code = _send(link, method, body)
    except requests.RequestException:
        code = 0
    if code == 401:
        Store(account=account).set_backrooms(None)
    if 200 <= code < 300:
        return True
    _pop_seen(account)  # unknown state: the next report sends again
    return False


def _expected(seen: dict, at: float) -> int:
    pos = seen["pos"] + (0 if seen["paused"] else int((at - seen["at"]) * 1000 * seen.get("rate", 1)))
    duration = seen["body"]["durationMs"]
    return min(pos, duration) if duration else pos


def _clear(account: str, link: dict) -> None:
    """Take down only what this server put up: a device that stops must not clear the Mac app's song."""
    seen = _seen.get(account)
    if seen and (not seen.get("id") or _deliver(account, link, "DELETE", None)):
        _set_seen(account, {"id": None})


def let_go(account: str, player: int) -> None:
    """This device stopped while another one plays. The Backrooms show one song, the other device's by now, which may have
    told them by itself: so tell them nothing, but don't keep this device's song alive there any longer."""
    with _acct_lock(account):
        if _seen.get(account, {}).get("player") == player:
            _pop_seen(account)


def _offer(account: str, link: dict, seen: dict) -> bool:
    """Tell a book, or keep it to ourselves and take down what was up: it waits here until the Backrooms take its kind."""
    media = seen["body"]["media"]
    if not _takes(account, link, media):
        _clear(account, link)
    elif not _deliver(account, link, "PUT", seen["body"]):
        _accepts[link["token"]] = (frozenset(), time.time())  # not sent again before they answer
    elif _takes(account, link, media):
        _set_seen(account, seen)
        return True
    _set_seen(account, {**seen, "id": None})  # turned off meanwhile: they kept nothing of it, nor of what was up before
    return False


def still_on(account: str, player: int) -> None:
    """This device told the place in a book: if the book here is the one it plays, that one is still on. Another device's word
    says nothing about it."""
    with _lock:
        if (seen := _seen.get(account)) and "heard" in seen and seen["player"] == player:
            seen["heard"] = time.time()


def report(account: str, now, clock: float | None = None, player: int | None = None, book=None) -> dict:
    """A device says what it plays: a song (`now`), a book or an episode (`book`), or nothing (both None)."""
    at = time.time() if clock is None else clock  # not monotonic: that stands still while the computer sleeps
    song, rate = playing(now, book), pace(book)
    with _acct_lock(account):
        link = Store(account=account).backrooms()
        if not link:
            _pop_seen(account)
            return {"shared": False}
        if link["paused"] or song is None:
            _clear(account, link)
            return {"shared": False}
        seen, what = _seen.get(account), key(song)
        if seen and seen.get("id") == what and seen["paused"] == song["paused"] and seen.get("rate", 1) == rate \
                and abs(_expected(seen, at) - song["positionMs"]) <= DRIFT_MS \
                and (song["paused"] or at - seen["at"] < KEEPALIVE):
            if book is not None:
                seen.update(heard=at, player=player)  # maybe another device, which goes on with it
            return {"shared": True}
        if book is not None:
            return {"shared": _offer(account, link, {"id": what, "pos": song["positionMs"], "paused": song["paused"], "at": at, "body": song,
                                                     "player": player, "rate": rate, "heard": at})}
        if _private(account, song["itemId"]):
            _clear(account, link)
            return {"shared": False}
        if not _deliver(account, link, "PUT", song):
            return {"shared": False}
        _set_seen(account, {"id": song["itemId"], "pos": song["positionMs"], "paused": song["paused"], "at": at, "body": song,
                            "player": player})
        return {"shared": True}


def recheck(account: str) -> None:
    """After a new privacy rule: take the song down if it is hidden now. No device reports one that simply plays on."""
    with _acct_lock(account):
        link, seen = Store(account=account).backrooms(), _seen.get(account)
        if link and seen and seen.get("id") and "itemId" in seen["body"] and _private(account, seen["id"]):
            _clear(account, link)


def tick(clock: float | None = None) -> int:
    """Keep each playing song alive in Backrooms until its end; a sleeping phone page sends nothing. A book too, and one that
    waits is told once they take it."""
    at = time.time() if clock is None else clock
    sent = 0
    with _lock:
        accounts = list(_seen.keys())
    for account in accounts:
        with _acct_lock(account):
            seen = _seen.get(account)
            if not seen:
                continue
            body = seen.get("body")
            if not body or seen["paused"] or not body["durationMs"]:
                continue
            pos = _expected(seen, at)
            if pos >= body["durationMs"]:
                _pop_seen(account)
                continue  # the song is over: Backrooms forgets it unless a device reports the next one
            book = "media" in body
            if book and at - seen["heard"] > QUIET:
                _pop_seen(account)  # Backrooms forgets it, until a device reports it again: where it is by then, only that one knows
                continue
            if at - seen["at"] < KEEPALIVE and not book:
                continue
            link = Store(account=account).backrooms()
            if not link or link["paused"]:
                _pop_seen(account)
                continue
            fresh = {**body, "positionMs": pos}
            if book:
                if at - seen["at"] >= KEEPALIVE or not (seen["id"] and _takes(account, link, body["media"])):
                    sent += _offer(account, link, {**seen, "id": key(body), "pos": pos, "at": at, "body": fresh})
                continue
            if _private(account, body["itemId"]):  # a rule added while the song plays, from the command line
                _clear(account, link)
                continue
            if _deliver(account, link, "PUT", fresh):
                _set_seen(account, {**seen, "pos": pos, "at": at, "body": fresh})
                sent += 1
    return sent


def start_keepalive(stop: threading.Event, every: float = 20.0) -> threading.Thread:
    def run():
        while not stop.wait(every):
            try:
                tick()
            except Exception:
                logger.exception("backrooms keepalive failed")
    return upkeep_thread("backrooms-keepalive", run)
