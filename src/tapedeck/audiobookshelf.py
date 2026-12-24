"""Audiobookshelf: a person's audiobooks and podcasts, played through Tapedeck from the server they already keep them on.

The server's address is one setting for everyone, chosen by the owner or an admin. Each person signs in with their own
Audiobookshelf name, so each keeps their own place in every book, and the place is Audiobookshelf's: a book started here
goes on in any of its apps, and the other way round. The password is used once and never kept. What is kept is the refresh
token Audiobookshelf gives for it, which changes at every use (_token), and no route returns it. It is good for the server
that gave it and is never sent to another: when the address changes, everyone signs in again.

An episode of a podcast plays as a book does: here "book" is either, and the id of an episode is its show's and its own
with a dot between them.

Books stay out of everything Tapedeck does with music: the listening history, recommendations, friends on this server and
AI agents never hear of them. The Backrooms do, once the person has chosen there who may see them (backrooms.py).
"""
import logging
import math
import re
import threading
import time
from html import unescape
from urllib.parse import quote

import requests

from . import __version__
from .covers import COVER_MAX_BYTES
from .http_pool import TTLCache, fetch_limited
from .models import Unreachable
from .service import BadRequest, Conflict, NotFound
from .settings import _address, _one_line
from .store import OWNER, Store

logger = logging.getLogger("tapedeck")

SIGN_IN = "Sign in to Audiobookshelf again in Settings"
GONE = "That is not in Audiobookshelf any more"
SILENT = "Audiobookshelf did not answer. Check that it is running"
_UUID = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
ID = re.compile(rf"\A({_UUID})(?:\.({_UUID}))?\Z")
IMAGES = ("image/jpeg", "image/png", "image/webp")
LISTENED_MAX = 600.0  # seconds of listening one report can add: the player reports every 15
ANSWER_MAX = 64 * 1024 * 1024  # the list of a library with 10,000 books is about 15 MB
SILENT_FOR = 5.0  # seconds: how long an address that did not answer is not asked again

_lock = threading.Lock()  # guards the dicts below; never held during I/O
_locks: dict[tuple[str, str], threading.Lock] = {}
_access: dict[str, tuple[str, str]] = {}  # account -> (address, access token): good for an hour, so never stored
_open: dict[str, tuple[tuple[str, str], str]] = {}  # account -> ((book, day), Audiobookshelf's play session for it)
_silent: dict[str, float] = {}  # address -> until when it counts as off
_files = TTLCache(200)  # (address, account, book) -> its audio files: every seek asks for one


def _lock_of(what: str, account: str) -> threading.Lock:
    with _lock:
        return _locks.setdefault((what, account), threading.Lock())


def _send(method: str, address: str, path: str, token: str | None = None, headers: dict | None = None,
          most: int | None = ANSWER_MAX, **more) -> requests.Response:
    """One request on a connection of its own: Audiobookshelf hangs up on an idle one after 5 seconds, so one kept for
    later can die just as it is used. Redirects are not followed: the token is for this address only. The answer is read
    whole, up to `most` bytes; with None the caller reads it and closes it."""
    sent = {"User-Agent": f"Tapedeck/{__version__}", **({"Authorization": f"Bearer {token}"} if token else {}), **(headers or {})}
    more = {"headers": sent, "timeout": (5, 30), "allow_redirects": False, **more}
    try:
        r = requests.request(method, f"{address}{path}", stream=True, **more) if most is None else \
            fetch_limited(requests, f"{address}{path}", method=method, max_bytes=most, **more)
    except requests.RequestException:  # never its text, which holds the address
        _silent[address] = time.monotonic() + SILENT_FOR
        raise Unreachable(SILENT) from None
    except ValueError:
        raise Unreachable("Audiobookshelf sent more than Tapedeck takes") from None
    _silent.pop(address, None)
    return r


def _awake(address: str) -> None:
    """A page asks for many things at once. When Audiobookshelf is off, only the first waits for it in vain."""
    if time.monotonic() < _silent.get(address, 0):
        raise Unreachable(SILENT)


def _json(r: requests.Response) -> dict:
    """The object it answered with. Anything else is something in between (a proxy's error page) or a server in trouble."""
    try:
        data = r.json() if r.ok else None
    except requests.JSONDecodeError:
        data = None
    if not isinstance(data, dict):
        raise Unreachable(f"Audiobookshelf could not answer (error {r.status_code})")
    return data


# ---- the connection ------------------------------------------------------------------------------
def status(account: str) -> dict:
    """state: "off", "on" or "expired" (they must sign in again). ready: this server has an Audiobookshelf address."""
    store = Store(account=account)
    link, address, admin = *_link(store), _may_choose(store)
    return {"state": "off" if not (link and address) else "on" if link["refresh"] else "expired",
            "username": link["username"] if link else None, "ready": bool(address),
            "can_choose": admin, "url": address if admin else None}


def _link(store: Store) -> tuple[dict | None, str | None]:
    """(this account's sign-in, the server's address). A sign-in for another address counts as ended. It is kept as it is, so
    it works again when the old address comes back."""
    link, address = store.audiobookshelf(), store.audiobookshelf_url()
    return ({**link, "refresh": None} if link and link["url"] != address else link), address


def _may_choose(store: Store) -> bool:
    return store.role(store.account) in (OWNER, "admin")


def connect(account: str, data: dict) -> dict:
    """Sign this person in. With "url", an admin also sets which Audiobookshelf this server uses, for everyone."""
    store = Store(account=account)
    if set(data) - {"url", "username", "password"}:
        raise BadRequest("send url, username and password")
    if "url" in data and not _may_choose(store):
        raise PermissionError("Only the owner or an admin of this server can choose its Audiobookshelf")
    if not _one_line(data.get("username"), 200) or not isinstance(data.get("password"), str) or not 0 < len(data["password"]) <= 1000:
        raise BadRequest("Type your Audiobookshelf username and password")
    address = _address(data["url"], "Audiobookshelf", 13378) if "url" in data else store.audiobookshelf_url()
    if not address:
        raise Conflict("The owner of this server has not added an Audiobookshelf yet")
    _check_server(address)
    r = _send("POST", address, "/login", headers={"x-return-tokens": "true"}, json={k: data[k] for k in ("username", "password")})
    if r.status_code == 401:
        raise ValueError("Audiobookshelf says that username or password is wrong")
    if r.status_code == 429:
        raise ValueError("Audiobookshelf had too many wrong passwords. Wait a few minutes and try again")
    user = _json(r).get("user") or {}
    if not user.get("refreshToken") or not user.get("accessToken"):
        raise ValueError("That Audiobookshelf is too old. Tapedeck needs version 2.26 or newer")
    with _lock_of("token", account):
        store.set_audiobookshelf({"url": address, "username": user["username"], "refresh": user["refreshToken"]})
        if "url" in data and address != store.audiobookshelf_url():  # it may have changed while this sign-in was on its way
            store.put_setting("audiobookshelf_url", address)
            store.note("settings", actor=account, detail="changed the Audiobookshelf address")
        _access[account] = (address, user["accessToken"])
    _open.pop(account, None)
    return status(account)


def _check_server(address: str) -> None:
    r = _send("GET", address, "/status")
    if r.is_redirect:
        raise ValueError("That address passes visitors on to another one. Use the address your browser shows when Audiobookshelf is open")
    try:
        about = r.json()
        found = about["app"] == "audiobookshelf"
    except (ValueError, LookupError, TypeError):
        found = False
    if not found:
        raise ValueError("Something answered at that address, but it is not Audiobookshelf")
    if "local" not in (about.get("authMethods") or ["local"]):
        raise ValueError("That Audiobookshelf only allows single sign-on. Turn on password sign-in there to connect it")


def disconnect(account: str) -> dict:
    """Forget the sign-in here, and end it there when Audiobookshelf answers. The address stays, for the others."""
    store = Store(account=account)
    with _lock_of("token", account):
        link = store.audiobookshelf()
        store.set_audiobookshelf(None)
        _access.pop(account, None)
    _open.pop(account, None)
    if link and link["refresh"]:
        try:
            _send("POST", link["url"], "/logout", headers={"x-refresh-token": link["refresh"]})
        except Unreachable:
            logger.info("Audiobookshelf did not answer the sign-out; it ends by itself after 30 days")
    return status(account)


def _token(account: str, dead: str | None = None) -> tuple[str, str]:
    """(address, access token). `dead` is a token that was just refused. A refresh token works once, so they are changed
    one at a time, and the new one is written down before anyone uses what came with it."""
    with _lock_of("token", account):
        store = Store(account=account)
        link, address = _link(store)
        if not link or not address:
            raise NotFound("Audiobookshelf is not connected")
        if not link["refresh"]:
            raise Conflict(SIGN_IN)
        _awake(address)
        have = _access.get(account)
        if have and have[0] == address and have[1] != dead:
            return have
        r = _send("POST", address, "/auth/refresh", headers={"x-refresh-token": link["refresh"]})
        if r.status_code == 401:
            store.renew_audiobookshelf({**link, "refresh": None})
            _access.pop(account, None)
            raise Conflict(SIGN_IN)
        user = _json(r).get("user") or {}
        if not user.get("refreshToken") or not user.get("accessToken"):
            raise Unreachable("Audiobookshelf could not answer")
        store.renew_audiobookshelf({**link, "refresh": user["refreshToken"]})
        _access[account] = (address, user["accessToken"])
        return _access[account]


def _ask(account: str, method: str, path: str, **more) -> requests.Response:
    """A request as this person. An access token ends after an hour: a refused one is changed once."""
    address, token = _token(account)
    r = _send(method, address, path, token, **more)
    if r.status_code == 401:
        r.close()
        address, token = _token(account, dead=token)
        r = _send(method, address, path, token, **more)
        if r.status_code == 401:
            r.close()
            raise Conflict(SIGN_IN)
    return r


def _ids(book_id: str) -> tuple[str, str | None]:
    """(what Audiobookshelf calls the item, the episode of it)."""
    m = ID.match(book_id)
    if not m:
        raise NotFound(GONE)
    return m[1], m[2]


def _own_id(thing: dict) -> str:
    """The id Audiobookshelf gives a book, a show or an episode. The apps build addresses on this server from it, so nothing
    but an id may come through."""
    if not isinstance(thing.get("id"), str) or not re.fullmatch(_UUID, thing["id"]):
        raise Unreachable("Audiobookshelf sent something Tapedeck does not know")
    return thing["id"]


def _known(thing: dict) -> bool:
    try:
        return bool(_own_id(thing))
    except Unreachable:
        return False


def _ask_book(account: str, method: str, book_id: str, path: str = "", **more) -> requests.Response:
    r = _ask(account, method, f"/api/items/{_ids(book_id)[0]}{path}", **more)
    if r.status_code in (403, 404):  # 403: this person may not see it
        r.close()
        raise NotFound(GONE)
    return r


# ---- books ---------------------------------------------------------------------------------------
def _place(p: dict | None) -> dict | None:
    if not p or not (p.get("isFinished") or p.get("currentTime")):
        return None
    return {"at": p.get("currentTime") or 0, "finished": bool(p.get("isFinished")), "updated": (p.get("lastUpdate") or 0) / 1000}


def _cover(item: dict) -> str | None:
    return f"/api/books/{_own_id(item)}/cover?v={int(item.get('updatedAt') or 0)}" if item["media"].get("coverPath") else None


def _book(item: dict, place: dict | None) -> dict:
    media, about = item["media"], item["media"]["metadata"]
    return {"id": _own_id(item), "title": about.get("title") or "Untitled", "author": about.get("authorName") or None,
            "narrator": about.get("narratorName") or None, "series": about.get("seriesName") or None, "show": None, "published": None,
            "duration": media.get("duration") or 0, "cover": _cover(item), "place": _place(place)}


def _episode(item: dict, episode: dict, place: dict | None) -> dict:
    show = item["media"]["metadata"].get("title") or "Untitled"
    return {"id": f"{_own_id(item)}.{_own_id(episode)}", "title": episode.get("title") or "Untitled", "author": show, "narrator": None, "series": None,
            "show": {"id": _own_id(item), "title": show}, "published": (episode.get("publishedAt") or 0) / 1000 or None,
            "duration": (episode.get("audioFile") or {}).get("duration") or 0, "cover": _cover(item), "place": _place(place)}


def books(account: str) -> dict:
    """{state, books, podcasts, episodes}: every book with sound in it, the ones they are in the middle of first (the last
    one heard on top), then all by title; the shows by title; and the episodes they are in the middle of. No sign-in, or one
    that ended, is a state and not an error: every page asks this at its start."""
    state = status(account)["state"]
    if state == "on":
        try:
            return {"state": state, **_shelves(account)}
        except Conflict:
            state = "expired"
    return {"state": state, "books": [], "podcasts": [], "episodes": []}


def _places(account: str) -> dict[tuple[str, str | None], dict]:
    """Where they are in everything they ever started: (item, episode) -> Audiobookshelf's record of it."""
    return {(p.get("libraryItemId"), p.get("episodeId")): p for p in _json(_ask(account, "GET", "/api/me")).get("mediaProgress") or []}


def _shelves(account: str) -> dict:
    places, books, podcasts, episodes = _places(account), [], [], []
    for library in _json(_ask(account, "GET", "/api/libraries")).get("libraries") or []:
        got = _json(_ask(account, "GET", f"/api/libraries/{quote(library['id'], safe='')}/items", params={"limit": 0, "minified": 1}))
        items = [i for i in got.get("results") or [] if _known(i) and not i.get("isMissing")]
        if library.get("mediaType") == "podcast":
            podcasts += [_show(i) for i in items if i["media"].get("numEpisodes")]
        else:
            books += [_book(i, places.get((i["id"], None))) for i in items if i["media"].get("numTracks")]
    books.sort(key=lambda b: b["title"].casefold())
    books.sort(key=lambda b: -b["place"]["updated"] if b["place"] and not b["place"]["finished"] else 0)
    if podcasts:
        for i in _json(_ask(account, "GET", "/api/me/items-in-progress", params={"limit": 50})).get("libraryItems") or []:
            if (e := i.get("recentEpisode")) and _known(i) and _known(e):
                episodes.append(_episode(i, e, places.get((i["id"], e["id"]))))
    return {"books": books, "podcasts": sorted(podcasts, key=lambda s: s["title"].casefold()), "episodes": episodes}


def _show(item: dict) -> dict:
    about = item["media"]["metadata"]
    return {"id": _own_id(item), "title": about.get("title") or "Untitled", "author": about.get("author") or None, "cover": _cover(item)}


def podcast(account: str, show_id: str) -> dict:
    """A show with its episodes that have sound, the newest first."""
    item = _json(_ask_book(account, "GET", show_id, params={"expanded": 1}))
    if item.get("mediaType") != "podcast":
        raise NotFound(GONE)
    places = _places(account)
    episodes = [_episode(item, e, places.get((item["id"], e["id"]))) for e in item["media"].get("episodes") or [] if _known(e) and e.get("audioFile")]
    return {**_show(item), "description": _plain(item["media"]["metadata"].get("description")),
            "episodes": sorted(episodes, key=lambda e: -(e["published"] or 0))}


def _plain(text: str | None) -> str | None:
    """A show's description comes from its feed, as HTML."""
    text = re.sub(r"<(?:br|/p|/li|/div)[^>]*>", "\n", text or "", flags=re.IGNORECASE)
    return re.sub(r"\n{3,}", "\n\n", unescape(re.sub(r"<[^>]*>", "", text))).strip() or None


def _find_episode(item: dict, episode_id: str) -> dict:
    found = next((e for e in item["media"].get("episodes") or [] if e["id"] == episode_id and e.get("audioFile")), None)
    if not found:
        raise NotFound(GONE)
    return found


def _sound(item: dict, episode_id: str | None) -> list[dict]:
    """The audio files of a book, or the one of an episode: {ino, start, duration}."""
    if episode_id:
        file = _find_episode(item, episode_id)["audioFile"]
        return [{"ino": file["ino"], "start": 0, "duration": file["duration"]}]
    return [{"ino": t["ino"], "start": t["startOffset"], "duration": t["duration"]} for t in item["media"].get("tracks") or []]


def book(account: str, book_id: str) -> dict:
    """One book or episode with its chapters, and its audio files as `files` (file 0, 1, …, each from `start` seconds)."""
    episode_id = _ids(book_id)[1]
    item = _json(_ask_book(account, "GET", book_id, params={"expanded": 1, "include": "progress", **({"episode": episode_id} if episode_id else {})}))
    about, place = item["media"]["metadata"], item.get("userMediaProgress")
    if episode_id:
        episode = _find_episode(item, episode_id)
        out, chapters = {**_episode(item, episode, place), "description": _plain(episode.get("description")), "year": None}, episode.get("chapters")
    else:
        out, chapters = {**_book(item, place), "description": about.get("descriptionPlain") or None, "year": about.get("publishedYear") or None}, item["media"].get("chapters")
    return {**out, "chapters": [{"title": (c.get("title") or "").strip() or f"Chapter {n}", "start": c["start"], "end": c["end"]} for n, c in enumerate(chapters or [], 1)],
            "files": [{"start": f["start"], "duration": f["duration"]} for f in _sound(item, episode_id)]}


def cover(account: str, book_id: str, px: int) -> tuple[bytes, str]:
    r = _ask_book(account, "GET", book_id, "/cover", params={"width": px, "format": "jpeg"}, most=COVER_MAX_BYTES)
    kind = r.headers.get("Content-Type", "").split(";")[0].strip().lower()
    if not r.ok or kind not in IMAGES:  # it is handed out from Tapedeck's own address, so never a page or a script
        raise Unreachable("Audiobookshelf did not send that cover")
    return r.content, kind


def audio(account: str, book_id: str, n: int, wanted: str | None) -> requests.Response:
    """Audio file `n` of a book, or the part of it the player asked for. The caller closes it."""
    key = (Store(account=account).audiobookshelf_url(), account, book_id)
    files = _files.get_or_load(key, 600, lambda: [f["ino"] for f in _sound(_json(_ask_book(account, "GET", book_id, params={"expanded": 1})), _ids(book_id)[1])])
    if not 0 <= n < len(files):
        raise NotFound("It has no such part")
    try:
        r = _ask_book(account, "GET", book_id, f"/file/{quote(str(files[n]), safe='')}", most=None,
                      headers={"Accept-Encoding": "identity", **({"Range": wanted} if wanted else {})})
    except NotFound:
        _files.pop(key)  # its files were replaced: the next try asks which it has now
        raise
    if r.status_code not in (200, 206, 416):
        r.close()
        raise Unreachable(f"Audiobookshelf did not send the audio (error {r.status_code})")
    return r


# ---- the place in a book -------------------------------------------------------------------------
def _seconds(value, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or value < 0:
        raise BadRequest(f"{name} must be a number of seconds")
    return float(value)


def keep_place(account: str, book_id: str, data: dict) -> dict:
    """The player is `at` this second, after `listened` seconds of listening since its last report. It goes through one of
    Audiobookshelf's own play sessions, so its listening statistics count too. Those live in its memory: after it
    restarted, or after another device took over, there is none and a new one is opened. So is one every day: Audiobookshelf
    counts all listening in a session on the day it began."""
    at, listened = _seconds(data.get("at"), "at"), min(_seconds(data.get("listened", 0), "listened"), LISTENED_MAX)
    what = (book_id, time.strftime("%Y-%m-%d"))
    with _lock_of("place", account):
        for _ in range(2):
            have = _open.get(account)
            if not have or have[0] != what:
                episode_id = _ids(book_id)[1]
                started = _json(_ask_book(account, "POST", book_id, f"/play/{episode_id}" if episode_id else "/play", json={
                    "deviceInfo": {"deviceId": f"tapedeck-{account}", "clientName": "Tapedeck", "clientVersion": __version__},
                    "mediaPlayer": "Tapedeck", "forceDirectPlay": True}))
                have = _open[account] = (what, started["id"])
            r = _ask(account, "POST", f"/api/session/{quote(have[1], safe='')}/sync", json={"currentTime": at, "timeListened": listened})
            if r.ok:
                return {"ok": True}
            _open.pop(account, None)
            if r.status_code != 404:
                break
    raise Unreachable("Audiobookshelf did not keep your place")
