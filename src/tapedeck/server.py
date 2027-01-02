"""tapedeck's HTTP side: JSON API for client apps and the web UI, an audio/cover proxy, and MCP for agents.

People sign in with a username and password (`POST /api/login`, like Sonarr/Radarr) and get a session token.
Two bearer tokens from the env file also work: TAPEDECK_OWNER_TOKEN (you, scripts) and TAPEDECK_AGENT_TOKEN
(agents). /mcp always runs in agent scope, whichever token is used. Media players can't set headers, so
`?t=<token>` works too; access logging stays off so tokens never land in a log.
"""
import asyncio
import base64
import contextlib
import hmac
import ipaddress
import json
import logging
import os
import platform
import re
import secrets
import sqlite3
import sys
import tempfile
import threading
import time
from collections import OrderedDict
from collections.abc import Callable
from functools import partial
from pathlib import Path

import requests
from starlette.applications import Starlette
from starlette.concurrency import run_in_threadpool
from starlette.datastructures import Headers, QueryParams
from starlette.middleware import Middleware
from starlette.middleware.gzip import GZipMiddleware
from starlette.requests import Request
from starlette.responses import (
    FileResponse,
    JSONResponse,
    RedirectResponse,
    Response,
    StreamingResponse,
)
from starlette.routing import Route
from starlette.staticfiles import StaticFiles

from . import (
    __version__,
    audiobookshelf,
    avatar,
    backrooms,
    config,
    discreet,
    exports,
    hls,
    http_pool,
    sealed,
    service,
    settings,
    spotify,
    stream,
)
from .admin import Admin, device_name, iphone_app
from .covers import (  # noqa: F401 - re-exported constants for callers/tests
    CARD_PX,
    COVER_DISK_MAX,
    COVER_HOSTS,
    COVER_MAX_BYTES,
    COVER_RETRY,
    COVERS_KEPT,
)
from .covers import cover_url as _cover_url
from .live import Live, music_drive_answers
from .models import Unreachable
from .service import BadRequest, Conflict, Deck, NotFound
from .social import Social
from .store import (
    OWNER,
    AccountDisabled,
    Store,
    UsernameTaken,
    close_all_thread_conns,
    close_thread_conns,
)
from .ytm import _is_upstream_error

logger = logging.getLogger("tapedeck")

API_FEATURES = frozenset({
    "jam_rate_sync",
    "yt_takeout_history",
    "taste_exclusions",
    "taste_blocklist",
    "flows",
    "song_bridge",
    "smart_repeat",
    "start_with_song",
})

WEB = Path(__file__).parent / "web"
_DEFAULT_COVERS = service.default_runtime().covers
_covers = _DEFAULT_COVERS._covers
_covers_lock = _DEFAULT_COVERS._covers_lock
_covers_inflight = _DEFAULT_COVERS._covers_inflight
_warming = _DEFAULT_COVERS._warming
_cover_failed = _DEFAULT_COVERS._cover_failed
_ORIG_REQUESTS_GET = requests.get


def _http_session() -> requests.Session:
    return _DEFAULT_COVERS.http_session()


def _http_get(url: str, **kwargs):
    """Use the pooled Session in production; honor monkeypatched requests.get in tests."""
    if requests.get is not _ORIG_REQUESTS_GET:
        return requests.get(url, **kwargs)
    return _DEFAULT_COVERS.http_session().get(url, **kwargs)


_DEFAULT_COVERS._http_get_override = _http_get
_DEFAULT_COVERS._covers_ref = lambda: _covers
_DEFAULT_COVERS._failed_ref = lambda: _cover_failed


class _YtDlpErrorMiddleware:
    """Translate yt_dlp DownloadError/ExtractorError to 502, and ytmusicapi's YTMusicServerError to 502 or 404, without
    importing either at startup."""

    def __init__(self, app):
        self.app = app

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        try:
            await self.app(scope, receive, send)
        except Exception as exc:
            refused = any(c.__name__ == "YTMusicServerError" for c in type(exc).__mro__)
            if _is_ytdlp_error(exc) or (refused and _is_upstream_error(exc)):
                resp = _upstream(Request(scope, receive), exc)
            elif refused:
                resp = JSONResponse({"error": "YouTube Music doesn't have this anymore."}, 404)
            else:
                raise
            await resp(scope, receive, send)


def _is_ytdlp_error(exc: BaseException) -> bool:
    """yt-dlp's DownloadError/ExtractorError or a subclass (GeoRestrictedError, UnsupportedError, ...), checked by
    class name so yt_dlp itself is never imported just to answer an error."""
    return any(c.__name__ in ("DownloadError", "ExtractorError") and c.__module__.startswith("yt_dlp")
               for c in type(exc).__mro__)


class _CachedStaticFiles(StaticFiles):
    """Long-lived immutable cache for fonts/icons, short cache for JS/CSS, no-cache for HTML/SW."""

    async def get_response(self, path: str, scope):
        resp = await super().get_response(path, scope)
        if resp.status_code == 200:
            p = path.lower()
            if p.endswith((".woff2", ".png", ".ico", ".jpg", ".webp")):
                resp.headers["Cache-Control"] = "public, max-age=31536000, immutable"
            elif p in ("", ".", "index.html", "sw.js", "manifest.webmanifest") or p.endswith(".html"):
                resp.headers["Cache-Control"] = "no-cache"
            elif p.endswith((".js", ".css")):
                # Not versioned in their URLs: revalidate (a cheap 304) so a new index.html never meets an old app.js.
                # (The ?v=2 on some is only for the service worker of 0.5.2; releases don't raise it.)
                resp.headers["Cache-Control"] = "no-cache"
        return resp


class _SelectiveGZip:
    """Compress JSON/HTML/CSS/JS while leaving songs and audiobooks untouched so audio streams aren't buffered."""

    def __init__(self, app):
        self.app = app
        self.gzip = GZipMiddleware(app, minimum_size=500, compresslevel=6)

    async def __call__(self, scope, receive, send):
        path = scope.get("path", "")
        if scope["type"] == "http" and (path.startswith("/api/stream/") or path.endswith((".m4s", "/init.mp4")) or path.startswith("/api/books/") and "/audio/" in path):
            await self.app(scope, receive, send)
            return
        await self.gzip(scope, receive, send)


def tokens() -> dict[str, str]:
    t = {"owner": os.environ.get("TAPEDECK_OWNER_TOKEN", ""), "agent": os.environ.get("TAPEDECK_AGENT_TOKEN", "")}
    if len(t["owner"]) < 16 or len(t["agent"]) < 16 or t["owner"] == t["agent"]:
        raise SystemExit("Set TAPEDECK_OWNER_TOKEN and TAPEDECK_AGENT_TOKEN (different, 16+ chars): run `tapedeck token --init`.")
    return t


def _extract_token(headers: Headers, query: QueryParams) -> str:
    auth = headers.get("authorization", "")
    return auth[7:].strip() if auth.lower().startswith("bearer ") else query.get("t", "")


def _env_who(given: str, toks: dict[str, str]) -> tuple[str, str] | None:
    for scope in ("owner", "agent"):
        if hmac.compare_digest(given.encode(), toks[scope].encode()):
            return scope, OWNER
    return None


def _db_who(given: str) -> tuple[str, str, sealed.Key | None] | None:
    hit = Store().signed_in(given)
    return ("owner", *hit) if hit else None


def who(headers: Headers, query: QueryParams, toks: dict[str, str]) -> tuple[str, str] | None:
    """(scope, account) for a request's token: the env owner/agent tokens, or a person's account token."""
    given = _extract_token(headers, query)
    if not given:
        return None
    hit = _env_who(given, toks) or _db_who(given)
    return hit[:2] if hit else None


SEEN_EVERY = 60.0
OPEN_PATHS = ("/api/health", "/api/login", "/api/setup", "/api/pair/claim")
LOOPBACK = ("127.0.0.1", "::1")


def _unwrap_ip(host: str) -> str:
    """Unwrap IPv4-mapped IPv6 addresses (e.g. '::ffff:127.0.0.1' -> '127.0.0.1') for dual-stack sockets."""
    if not host:
        return ""
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return host
    mapped = getattr(ip, "ipv4_mapped", None)
    return str(mapped) if mapped is not None else str(ip)


# The last request that reached us through Tailscale (Serve or Funnel), for the Mac app's "your phone is
# connected" moment. In memory only: it answers "has a phone got through since the server started?".
_remote: dict | None = None


def forget_remote() -> None:
    global _remote
    _remote = None


def _device(ua: str) -> str:
    if iphone_app(ua):
        return "iPhone"
    ua = ua.lower()
    for key, name in (("iphone", "iPhone"), ("ipad", "iPad"), ("android", "Android phone")):
        if key in ua:
            return name
    return "computer"


def _note_remote(scope) -> None:
    """Tailscale Serve proxies to 127.0.0.1 and adds Tailscale-User-Login for tailnet visitors
    (https://tailscale.com/kb/1312/serve, "Identity headers"; it strips copies a client sends) or
    Tailscale-Funnel-Request for internet ones (ipn/ipnlocal/serve.go). Anyone else talking to us directly
    isn't loopback, so a LAN client can't fake a visit. Called only for signed-in /api/ requests."""
    global _remote
    client = scope.get("client") or ("", 0)
    if not _is_loopback(client[0]) or scope["path"] == "/api/health":
        return
    hd = Headers(scope=scope)
    via = "tailnet" if hd.get("tailscale-user-login") else "internet" if hd.get("tailscale-funnel-request") else None
    if via:
        _remote = {"at": time.time(), "via": via, "device": _device(hd.get("user-agent", ""))}


def client_ip(request: Request) -> str:
    """The real client: behind Tailscale Serve/Funnel every request comes from loopback, and Serve sets
    X-Forwarded-For to the caller (ipn/ipnlocal/serve.go). The header is trusted only from loopback, and only on a
    server set up behind Serve (TAPEDECK_BEHIND_TAILSCALE_SERVE=1, which the Mac app writes): anywhere else any
    local process or same-host proxy could send those headers with a fresh address and never reach the limit."""
    raw_peer = request.client.host if request.client else "?"
    peer = _unwrap_ip(raw_peer) if raw_peer != "?" else "?"
    hd = request.headers
    # Only a request Tailscale proxied (it sets and strips these markers) gets its forwarded address used, and
    # then the rightmost entry: the one the proxy added. Serve replaces the header, so there is just one.
    via_tailscale = hd.get("tailscale-user-login") or hd.get("tailscale-funnel-request")
    fwd = hd.get("x-forwarded-for", "").split(",")[-1].strip()[:64]
    behind_serve = os.environ.get("TAPEDECK_BEHIND_TAILSCALE_SERVE", "").strip().lower() in ("1", "true", "yes")
    if not (behind_serve and _is_loopback(peer) and via_tailscale and fwd):
        return peer
    fwd = _unwrap_ip(fwd)
    # One IPv6 customer gets a whole /64; counting each address apart would let them rotate past the limit.
    with contextlib.suppress(ValueError):
        if ipaddress.ip_address(fwd).version == 6:
            return str(ipaddress.ip_network(f"{fwd}/64", strict=False))
    return fwd


class Auth:
    """Every /api/* (except /api/health) and /mcp request needs a token; /mcp is owner-account only in agent scope."""

    def __init__(self, app, toks: dict[str, str]):
        self.app, self.toks = app, toks
        self._seen: OrderedDict[int, float] = OrderedDict()  # token -> when it was last written down as used

    async def _touch(self, account: str, given: str, ua: str) -> None:
        """Remember that this account and device were here, at most once a minute each."""
        now, k = time.time(), hash(given)
        if now - self._seen.get(k, 0.0) < SEEN_EVERY:
            return
        self._seen[k] = now
        self._seen.move_to_end(k)
        while len(self._seen) > 1000:
            self._seen.popitem(last=False)
        try:
            await _thread(lambda: Store().touch(account, given, device_name(ua), now))
        except sqlite3.Error:  # a busy database must not fail the request over a "last seen" time
            logger.warning("could not record a last-seen time", exc_info=True)

    async def __call__(self, scope, receive, send):
        if scope["type"] == "http":
            path = scope["path"]
            is_mcp = path.startswith("/mcp")
            if (path.startswith("/api/") and path not in OPEN_PATHS) or is_mcp:
                given = _extract_token(Headers(scope=scope), QueryParams(scope.get("query_string", b"")))
                if not given:
                    w = None
                else:
                    w = _env_who(given, self.toks)
                    if w is None:
                        w = await _thread(lambda: _db_who(given))
                if not w:
                    await JSONResponse({"error": "missing or wrong token"}, 401,
                                       headers={"WWW-Authenticate": "Bearer"})(scope, receive, send)
                    return
                if is_mcp and w[1] != OWNER:
                    await JSONResponse({"error": "MCP is available to the owner account only"}, 403)(scope, receive, send)
                    return
                state = scope.setdefault("state", {})
                state["scope"] = "agent" if is_mcp else w[0]
                state["account"] = OWNER if is_mcp else w[1]
                state["key"] = None if is_mcp or len(w) < 3 else w[2]  # a fixed token opens no encrypted history
                if state["scope"] == "owner":
                    await self._touch(w[1], given, Headers(scope=scope).get("user-agent", ""))
                if path.startswith("/api/"):
                    _note_remote(scope)  # signed in: a scanner on a public address doesn't count as your phone
        await self.app(scope, receive, send)


def _rt(request: Request) -> service.Runtime:
    app = getattr(request, "app", None)
    state = getattr(app, "state", None)
    rt = getattr(state, "runtime", None)
    return rt if rt is not None else service.default_runtime()


class SignedOut(Exception):
    """The caller's access ended after the request came in: while its body was still arriving, say."""


def deck(request: Request) -> Deck:
    """The caller's Deck. Built after the body is read, so a request that changes something asks once more whether the
    person still has access: an admin may have turned the account off, deleted it or reset its password meanwhile."""
    account = request.state.account
    if account != OWNER and request.method not in ("GET", "HEAD"):
        given = _extract_token(request.headers, request.query_params)
        if Store().account_for_token(given) != account:
            raise SignedOut
    if request.state.key:
        service.resume_with(request.state.key, _rt(request))
    return Deck(request.state.scope, account=request.state.account, runtime=_rt(request), key=request.state.key)


BODY_MAX, OPEN_BODY_MAX = 4 * 1024 ** 2, 64 * 1024  # bytes of JSON; without a token it is a name, a password or a code


async def body(request: Request) -> dict:
    raw, most = bytearray(), OPEN_BODY_MAX if request.scope["path"] in OPEN_PATHS else BODY_MAX
    async for chunk in request.stream():  # counted as it arrives: Content-Length can be missing or wrong
        raw += chunk
        if len(raw) > most:
            raise ValueError("That request is too large")
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as e:
        raise ValueError("body must be JSON") from e
    if isinstance(data, dict):
        return data
    raise ValueError("body must be a JSON object")


def ok(data, status: int = 200) -> JSONResponse:
    return JSONResponse(data, status)


# ---- catalog -------------------------------------------------------------------------------
def r_search(request):
    q = request.query_params
    include_videos = str(q.get("videos", "")).strip().lower() in ("1", "true", "yes", "on")
    return ok(deck(request).search(
        q.get("q", ""),
        q.get("kind", "songs"),
        min(int(q.get("limit", 20)), 50),
        source=q.get("source", "youtube"),
        include_videos=include_videos,
    ))


def r_lyrics(request):
    return ok(deck(request).lyrics(request.path_params["id"]))


def r_album(request):
    return ok(deck(request).album(request.path_params["id"]))


def r_artist(request):
    return ok(deck(request).artist(request.path_params["id"]))


def r_playlist(request):
    return ok(deck(request).playlist(request.path_params["id"]))


def r_radio(request):
    return ok(deck(request).radio(request.path_params["id"]))


def r_track(request):
    return ok(deck(request).track(request.path_params["id"]))


def r_smart_repeat(request):
    return ok(deck(request).smart_repeat(request.path_params["id"]))


def r_spotify(request):
    name, tracks, truncated = spotify.fetch(request.query_params.get("link", ""))
    return ok({"name": name, "truncated": truncated, "tracks": [t.to_dict() for t in tracks]})


# ---- personal ------------------------------------------------------------------------------
def _listener_tz(request) -> int:
    """`tz`: minutes behind UTC, 0 when absent. A client that sends it teaches the feed the listener's clock."""
    raw = request.query_params.get("tz")
    if raw is None:
        return 0
    try:
        tz = int(raw)
    except ValueError as e:
        raise ValueError("tz must be minutes, like JavaScript's getTimezoneOffset()") from e
    deck(request).learn_clock(tz)
    return tz


def r_feed(request):
    rt = _rt(request)
    _listener_tz(request)
    d = deck(request)
    feed = d.feed(refresh=request.query_params.get("refresh") == "1")
    rt.covers.warm_later(feed, get_fn=_cover_for(rt, d.account))  # usually all cached already; a refresh brings new ones
    return ok(feed)


def r_library(request):
    return ok(deck(request).library(int(request.query_params.get("limit", 200))))


async def r_playlist_items(request):
    pid = request.path_params["pid"]
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).playlist_items(pid)))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).add_playlist_item(pid, data.get("track"), data.get("slot", 1e9))), 201)


async def r_playlist_item(request):
    """DELETE removes a streamed entry; PUT {slot} moves it (the app sends final positions after an edit)."""
    pid, item = request.path_params["pid"], int(request.path_params["item"])
    if request.method == "PUT":
        data = await body(request)
        found = await _thread(lambda: deck(request).move_playlist_item(pid, item, data.get("slot")))
    else:
        found = await _thread(lambda: deck(request).remove_playlist_item(pid, item))
    if not found:
        raise NotFound("no such playlist entry")
    return ok({"ok": True})


async def r_my_playlists(request):
    if request.method == "GET":
        has = (request.query_params.get("has") or "").strip()[:64] or None  # ?has=<video id>: each row says if it holds that song
        return ok(await _thread(lambda: deck(request).my_playlists(has)))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).create_playlist(data.get("name"))), 201)


async def r_my_playlist(request):
    pid = request.path_params["pid"]
    if request.method in ("GET", "HEAD"):  # the router lets HEAD in with GET, and the last branch here deletes
        return ok(await _thread(lambda: deck(request).my_playlist(pid)))
    if request.method == "PUT":
        data = await body(request)
        found = await _thread(lambda: deck(request).rename_playlist(pid, data.get("name")))
    else:
        found = await _thread(lambda: deck(request).delete_playlist(pid))
    if not found:
        raise NotFound("no such playlist")
    return ok({"ok": True})


async def r_my_playlist_import(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).import_playlist(data.get("link"), data.get("into"))), 201)


IMPORT_MAX = 4 * 1024 ** 3  # a Takeout zip with videos left in can be gigabytes; the library files are megabytes
IMPORT_FILES_MAX = 200 * 1024 ** 2


def _json_export(raw: bytes | bytearray) -> "exports.Export":
    """The JSON a browser or the Mac app sends for an unpacked folder, as an Export. Runs on a worker thread."""
    try:
        data = json.loads(raw)
    except (json.JSONDecodeError, UnicodeDecodeError) as e:
        raise ValueError("body must be JSON") from e
    if isinstance(raw, bytearray):
        raw.clear()
    if isinstance(data, list) and exports.is_youtube_history(data):
        return exports.Export.from_files({"watch-history.json": json.dumps(data).encode()})
    if not isinstance(data, dict):
        raise BadRequest("body must be a JSON object")
    files, binary, zips = data.get("files") or {}, data.get("raw") or {}, data.get("zips") or {}
    for what, m in (("files", files), ("raw", binary), ("zips", zips)):
        if not isinstance(m, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in m.items()):
            raise BadRequest(f'{what} must be {{"path": "{"text" if what == "files" else "base64"}"}}')
    try:
        decoded = {k: base64.b64decode(v, validate=True) for k, v in binary.items()}
        raw_zips = {k: base64.b64decode(v, validate=True) for k, v in zips.items()}
    except ValueError as e:
        raise ValueError("raw and zips must be base64") from e
    return exports.Export.from_files({**{k: v.encode() for k, v in files.items()}, **decoded}, raw_zips)


async def r_my_import(request):
    """GET: the latest library import and its progress. POST: start one, from the export zip as the raw body
    (Content-Type application/zip), or from JSON picked out of a folder: {"files": {"path/in/export": "text"},
    "raw": {path: base64} for files whose bytes matter (a UTF-16 text export), "zips": {path: base64}}."""
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).library_import()))
    if request.state.scope != "owner":
        raise PermissionError("library imports is owner-only")
    await _thread(lambda: deck(request).check_import_free())
    ctype = request.headers.get("content-type", "").split(";")[0].strip().lower()
    replace_history = str(request.query_params.get("replace", "")).strip().lower() in ("1", "true", "yes")
    if ctype == "application/json":
        raw = bytearray()
        async for chunk in request.stream():  # counted as it arrives: Content-Length can be missing or wrong
            raw += chunk
            if len(raw) > IMPORT_FILES_MAX:
                raise ValueError("Those files are too large to be a music library")

        def run_json_import():
            nonlocal replace_history
            try:
                parsed = json.loads(raw)
                if isinstance(parsed, dict) and parsed.get("replace") is True:
                    replace_history = True
            except (json.JSONDecodeError, UnicodeDecodeError):
                pass
            return deck(request).import_library(_json_export(raw), replace_history=replace_history)

        # Decoding up to 200 MB and opening the zips inside is CPU work: off the event loop, with zero extra copy.
        return ok(await _thread(run_json_import), 201)
    tmp = config.data_dir() / "import-upload"
    tmp.mkdir(parents=True, exist_ok=True)
    path = tmp / f"{secrets.token_hex(8)}.zip"
    # An encrypted account's export goes to a file without a name: nobody can open it, and it is gone when this ends.
    hidden = await _thread(lambda: Store(account=request.state.account).encrypted)
    upload = tempfile.TemporaryFile(dir=tmp) if hidden else path.open("w+b")  # noqa: SIM115 - closed below
    try:
        import anyio
        size = 0
        with upload as f:
            async for chunk in request.stream():
                size += len(chunk)
                if size > IMPORT_MAX:
                    raise ValueError("That file is larger than 4 GB. In Google Takeout, leave out videos.")
                if chunk:
                    await anyio.to_thread.run_sync(f.write, chunk)
            if hidden and size:
                f.seek(0)
                return ok(await _thread(lambda: deck(request).import_library(
                    exports.Export.from_open(f), replace_history=replace_history)), 201)
        if not size:
            raise ValueError("Choose the zip file your music service sent you")
        return ok(await _thread(lambda: deck(request).import_library(
            exports.Export.from_path(path), replace_history=replace_history)), 201)
    finally:
        path.unlink(missing_ok=True)  # everything needed is in the database once the import has started


def r_playlist_forget(request):
    return ok({"removed": deck(request).drop_playlist(request.path_params["pid"])})


def r_likes(request):
    return ok(deck(request).likes())


def r_dislikes(request):
    return ok(deck(request).dislikes(_whole(request.query_params.get("limit", "200"), "limit")))


def r_undislike(request):
    return ok({"removed": deck(request).undislike(request.path_params["id"])})


def r_taste(request):
    return ok(deck(request).taste())


async def r_taste_suggest(request):
    return ok(await _thread(lambda: deck(request).taste_suggest()))


async def r_taste_seed(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).taste_seed(data.get("artists"))))


async def r_taste_history(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).taste_history()))
    source = (request.query_params.get("source") or "").strip().lower() or None
    return ok(await _thread(lambda: deck(request).clear_taste_history(source)))


async def _optional_body(request) -> dict:
    raw = await request.body()
    if not raw.strip():
        return {}
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as e:
        raise ValueError("body must be JSON") from e
    if not isinstance(data, dict):
        raise BadRequest("body must be a JSON object")
    return data


async def r_taste_exclusions(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).taste_exclusions()))
    if request.method == "POST":
        data = await body(request)
        return ok(await _thread(lambda: deck(request).add_taste_exclusion(
            data.get("kind", ""), data.get("target_id", ""))), 201)
    data = await _optional_body(request)
    kind = data.get("kind") or request.query_params.get("kind", "")
    target_id = data.get("target_id") or request.query_params.get("target_id", "")
    removed = await _thread(lambda: deck(request).remove_taste_exclusion(kind, target_id))
    return ok({"ok": True, "removed": removed})


def r_taste_exclusion_delete(request):
    removed = deck(request).remove_taste_exclusion(request.path_params["kind"], request.path_params["target_id"])
    if not removed:
        raise NotFound("no such taste exclusion")
    return ok({"ok": True, "removed": True})


async def r_taste_blocklist(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).taste_blocklist()))
    if request.method == "POST":
        data = await body(request)
        key_ = data.get("key") or data.get("label") or data.get("name") or ""
        label = data.get("label") or data.get("name") or data.get("key")
        return ok(await _thread(lambda: deck(request).add_taste_block(
            data.get("kind", ""), key_, label)), 201)
    data = await _optional_body(request)
    kind = data.get("kind") or request.query_params.get("kind", "")
    key_ = data.get("key") or data.get("label") or data.get("name") or request.query_params.get("key", "")
    removed = await _thread(lambda: deck(request).remove_taste_block(kind, key_))
    return ok({"ok": True, "removed": removed})


def r_taste_block_delete(request):
    removed = deck(request).remove_taste_block(request.path_params["kind"], request.path_params["key"])
    if not removed:
        raise NotFound("no such taste blocklist entry")
    return ok({"ok": True, "removed": True})


async def r_flows(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).list_flows()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).create_flow(data)), 201)


async def r_flow(request):
    fid = request.path_params["id"]
    if request.method in ("GET", "HEAD"):
        return ok(await _thread(lambda: deck(request).get_flow(fid)))
    if request.method == "PUT":
        data = await body(request)
        return ok(await _thread(lambda: deck(request).update_flow(fid, data)))
    deleted = await _thread(lambda: deck(request).delete_flow(fid))
    if not deleted:
        raise NotFound("no such flow")
    return ok({"ok": True})


async def r_flow_refresh(request):
    fid = request.path_params["id"]
    return ok(await _thread(lambda: deck(request).refresh_flow(fid)))


async def r_flow_save(request):
    fid = request.path_params["id"]
    data = await _optional_body(request)
    return ok(await _thread(lambda: deck(request).save_flow_as_playlist(fid, data.get("name"))), 201)


async def r_bridge(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).bridge_songs(
        data.get("from_id", ""),
        data.get("to_id", ""),
        length=data.get("length", 5),
        avoid=data.get("avoid") or (),
    )))


def r_bridge_seeds(request):
    q = request.query_params
    return ok(deck(request).bridge_seeds(q.get("q", ""), _whole(q.get("limit", "12"), "limit")))


async def r_profile(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).profile()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).set_profile(data)))


async def r_my_avatar(request):
    """PUT the raw bytes of a picture to make it yours; DELETE takes it away."""
    _owner_scope(request)
    if request.method == "DELETE":
        return ok(await _thread(lambda: deck(request).set_avatar(None)))
    raw = bytearray()
    async for chunk in request.stream():  # counted as it arrives: Content-Length can be missing or wrong
        raw += chunk
        if len(raw) > avatar.MAX_BYTES:
            raise avatar.TooBig(f"That picture is larger than {avatar.MAX_BYTES // 1024 ** 2} MB")
    return ok(await _thread(lambda: deck(request).set_avatar(bytes(raw))))


def r_avatar(request):
    """A person's picture, for anyone signed in (never an agent)."""
    jpeg, ver = deck(request).avatar_of(request.path_params["account"])
    headers = {"ETag": f'"{ver}"', "Cache-Control": "private, max-age=31536000, immutable",
               "X-Content-Type-Options": "nosniff"}
    if request.headers.get("if-none-match") == headers["ETag"]:
        return Response(status_code=304, headers=headers)
    return Response(jpeg, media_type="image/jpeg", headers=headers)


def r_history(request):
    if request.method == "DELETE":
        return ok({"removed": deck(request).clear_history()})
    return ok(deck(request).history(min(int(request.query_params.get("limit", 50)), 500)))


def r_recap(request):
    q = request.query_params
    return ok(deck(request).recap(q.get("period", ""), _listener_tz(request)))


def r_outside(request):
    return ok(deck(request).outside())


def r_history_entry(request):
    return ok({"removed": deck(request).clear_history(int(request.path_params["id"]))})


def r_autoplay(request):
    q = request.query_params
    exclude = [v for v in (q.get("exclude") or "").split(",") if v]
    return ok(deck(request).autoplay(request.path_params["id"], exclude[:200], q.get("limit", 10)))


EVENT_MAX_AGE = 90 * 86400


def _happened(at) -> float | None:
    """When an event was, from the `at` an app sends with one that had to wait. None is now: for one without it, and for a
    time that can't be right (a phone's clock can be wrong)."""
    now, number = time.time(), isinstance(at, (int, float)) and not isinstance(at, bool)
    return at if number and now - EVENT_MAX_AGE <= at <= now else None


async def r_event(request):
    data = await body(request)
    _note(request)
    at = _happened(data.get("at"))
    playlist_id = data.get("playlist_id") or data.get("context_playlist_id")
    track = await _thread(lambda: deck(request).event(
        data.get("track") or {}, data.get("event", ""), at, playlist_id=playlist_id,
    ))
    request.app.state.live.heard(Store.session_key(_extract_token(request.headers, request.query_params)),
                                 request.state.account, device_name(request.headers.get("user-agent", "")), track,
                                 data["event"], at)
    return ok({"ok": True})


def _owner_scope(request) -> str:
    if request.state.scope != "owner":
        raise PermissionError("owner only")
    return request.state.account


async def r_backrooms(request):
    """The account's Backrooms link: the Mac app hands it over (PUT), any app may pause it (PATCH {paused}) or end it
    (DELETE ?end=1; a plain DELETE only removes the copy here); nothing ever returns the token."""
    account = _owner_scope(request)
    if request.method == "GET":
        return ok(await _thread(lambda: backrooms.status(account)))
    if request.method == "DELETE":
        def forget():
            if backrooms.status(account)["paused"]:  # without a link there is no pause
                request.app.state.social.listening.restart(account)
            return backrooms.forget(account, end=request.query_params.get("end") == "1", linked=request.query_params.get("linked"))
        return ok(await _thread(forget))
    # The server's owner can read what is stored here: a person must not leave their Backrooms token with it.
    if account != OWNER:
        raise PermissionError("only the owner account can link Backrooms on this server")
    data = await body(request)

    def apply():
        paused = backrooms.status(account)["paused"]
        out = (backrooms.pause(account, data, linked=request.query_params.get("linked")) if request.method == "PATCH"
               else backrooms.adopt(account, data))
        if paused and not out["paused"]:
            request.app.state.social.listening.restart(account)
        return out
    return ok(await _thread(apply))


def _player(request, data: dict) -> int:
    """Stands for the one player a report comes from: its sign-in, its device (several can use one token), and in a browser
    the page, as two tabs share both."""
    return hash((_extract_token(request.headers, request.query_params), request.headers.get("user-agent"), str(data.get("page"))))


async def r_backrooms_now(request):
    account = _owner_scope(request)
    data = await body(request)

    def report():
        # People on this server first: the Backrooms can take seconds to answer, and the song plays on meanwhile.
        listening, player, now, book = request.app.state.social.listening, _player(request, data), data.get("now"), data.get("book")
        listening.report(account, now, player, book)
        if listening.plays_another(account, now, book):  # a paused song on a second device doesn't take its place
            backrooms.let_go(account, player)
            return {"shared": False}
        return backrooms.report(account, now, player=player, book=book)
    return ok(await _thread(report))


# ---- audiobooks and podcasts (audiobookshelf.py) -------------------------------------------------
BOOK_THREADS = 8  # how many requests may wait for Audiobookshelf at a time: when it hangs, music still has every thread
BOOK_READS = 16  # the same for its sound on the way to players, each of which waits for the next piece


async def _shelf(request, fn):
    """fn(account) for a person, on one of the threads kept for Audiobookshelf. More requests than that wait in line."""
    import anyio
    account, state = _owner_scope(request), request.app.state
    if not hasattr(state, "book_threads"):
        state.book_threads, state.book_reads = anyio.CapacityLimiter(BOOK_THREADS), anyio.CapacityLimiter(BOOK_READS)
    return await anyio.to_thread.run_sync(lambda: fn(account), limiter=state.book_threads)


async def r_audiobookshelf(request):
    """This person's Audiobookshelf sign-in: GET how it stands, PUT {url?, username, password}, DELETE. No answer holds a token."""
    _owner_scope(request)
    if request.method == "GET":
        return ok(await _shelf(request, audiobookshelf.status))
    if request.method == "DELETE":
        return ok(await _shelf(request, lambda _: audiobookshelf.disconnect(deck(request).account)))
    data = await body(request)
    return ok(await _shelf(request, lambda _: audiobookshelf.connect(deck(request).account, data)))


async def r_books(request):
    return ok(await _shelf(request, audiobookshelf.books))


async def r_podcast(request):
    return ok(await _shelf(request, lambda me: audiobookshelf.podcast(me, request.path_params["id"])))


async def r_book(request):
    return ok(await _shelf(request, lambda me: audiobookshelf.book(me, request.path_params["id"])))


async def r_book_cover(request):
    size = max(60, min(int(request.query_params.get("s", 544)), 1200))
    data, kind = await _shelf(request, lambda me: audiobookshelf.cover(me, request.path_params["id"], size))
    return Response(data, media_type=kind, headers={"Cache-Control": "private, max-age=604800", "X-Content-Type-Options": "nosniff"})


async def r_book_audio(request):
    up = await _shelf(request, lambda me: audiobookshelf.audio(me, request.path_params["id"], request.path_params["n"], request.headers.get("range")))
    kind = up.headers.get("Content-Type", "").split(";")[0].strip().lower()
    out = {"Accept-Ranges": "bytes", "X-Content-Type-Options": "nosniff",
           **{k: up.headers[k] for k in ("Content-Length", "Content-Range") if k in up.headers}}
    if request.method == "HEAD" or up.status_code == 416:
        up.close()
        if up.status_code == 416:  # its body is an error page, which is not passed on
            out.pop("Content-Length", None)
        return Response(status_code=up.status_code, headers=out)
    return _relay(up, up.status_code, kind if kind.startswith("audio/") else "application/octet-stream", out, limiter=request.app.state.book_reads)


async def r_book_place(request):
    _owner_scope(request)
    data = await body(request)

    def keep(_):
        backrooms.still_on(request.state.account, _player(request, data))
        return audiobookshelf.keep_place(deck(request).account, request.path_params["id"], data)
    return ok(await _shelf(request, keep))


def r_private_check(request):
    private = deck(request).private_check(request.query_params.get("video_id", ""))
    # The Mac app tells the Backrooms what it plays by itself, and asks here first: a pause made in another app counts there too.
    private = private or backrooms.status(request.state.account)["paused"]
    return JSONResponse({"private": private}, headers={"Cache-Control": "no-store"})


async def r_rules(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).rules()))
    data = await body(request)

    def add():
        rule = deck(request).add_rule(data.get("kind", ""), data.get("key", ""), data.get("ref"), data.get("label"))
        backrooms.recheck(request.state.account)
        return rule
    return ok(await _thread(add), 201)


async def r_permissions(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).permissions()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).set_permissions(data)))


async def r_privacy_settings(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).privacy_settings()))
    data = await body(request)
    if "visitor_reporting" not in data or not isinstance(data["visitor_reporting"], bool):
        raise ValueError("visitor_reporting must be a boolean")
    return ok(await _thread(lambda: deck(request).set_visitor_reporting(data["visitor_reporting"])))


async def r_visitor_reset(request):
    return ok(await _thread(lambda: deck(request).reset_visitor_id()))


async def r_export(request):
    data = await _thread(lambda: deck(request).export_data())
    safe_account = re.sub(r"[^A-Za-z0-9_-]", "_", data.get("account") or "owner")
    return JSONResponse(
        data,
        headers={
            "Content-Disposition": f'attachment; filename="tapedeck-export-{safe_account}.json"',
            "Cache-Control": "no-store",
        },
    )


async def r_reset_taste(request):
    return ok(await _thread(lambda: deck(request).reset_taste()))


async def r_proxy(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).proxy_status()))
    data = await body(request)
    if "url" not in data:
        raise ValueError("url is required (use null or empty string to clear)")
    return ok(await _thread(lambda: deck(request).set_proxy(data.get("url"))))


async def r_proxy_test(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).test_proxy(data.get("url"))))


async def r_prefetch(request):
    data = await body(request)
    return ok({"queued": await _thread(lambda: deck(request).prefetch(data.get("video_ids")))}, 202)


def r_check_stream(request):
    rt = _rt(request)
    deck(request)._owner_only("the stream check")
    if rt is service.default_runtime():
        ok_, detail = service.check_stream()
        if not ok_:
            service.note_stream(False, detail)
    else:
        ok_, detail = rt.streams.check_stream()
        if not ok_:
            rt.streams.note_stream(False, detail)
    return ok({"youtube": ok_, "detail": detail})


def r_rule_delete(request):
    if not deck(request).remove_rule(int(request.path_params["id"])):
        raise NotFound("no such rule")
    return ok({"ok": True})


def r_jobs(request):
    return ok(deck(request).jobs(min(int(request.query_params.get("limit", 30)), 200)))


async def r_download(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).enqueue(data.get("items"), data.get("label"))), 202)


def r_undo(request):
    return ok({"removed": deck(request).undo(int(request.path_params["id"]))})


def r_status(request):
    return ok({**deck(request).status(), "features": sorted(API_FEATURES)})


def r_whoami(request):
    d = deck(request)
    out = {"scope": request.state.scope, "account": request.state.account, "username": None,
           "permissions": d.permissions(), "may": d.may(), "server_name": d.store.server_name() or settings.NAME, "role": "agent",
           "display_name": None, "avatar": None, "history_encrypted": d.store.encrypted, "history_locked": d.store.locked}
    if request.state.scope == "owner":
        out.update(username=d.store.login_for(d.account), role=d.store.role(d.account), display_name=d.store.shown_name(),
                   avatar=avatar.url(d.account, d.store.avatar_version()))
    return ok(out)


# ---- admin: /api/admin/* -------------------------------------------------------------------------
def _admin(request) -> Admin:
    """The caller as an admin; raises PermissionError (403) for a person or an agent. Every admin route starts here."""
    return Admin(deck(request), request.app.state.live, _extract_token(request.headers, request.query_params))


def _private(data, status: int = 200) -> JSONResponse:
    return JSONResponse(data, status, headers={"Cache-Control": "no-store"})


async def r_admin_users(request):
    if request.method == "GET":
        return _private({"users": await _thread(lambda: _admin(request).users())})
    await _thread(lambda: _admin(request))  # refuse before reading what they sent
    data = await body(request)
    return _private(await _thread(lambda: _admin(request).create(data)), 201)


async def r_admin_user(request):
    account = request.path_params["account"]
    if request.method == "GET":
        return _private(await _thread(lambda: _admin(request).user(account)))
    if request.method == "DELETE":
        def delete():
            done = _admin(request).delete(account)
            request.app.state.social.jams.settle()  # now, before someone new gets the same name
            return done
        return _private(await _thread(delete))
    await _thread(lambda: _admin(request))
    data = await body(request)
    after = request.app.state.social.listening.after
    return _private(await _thread(lambda: after(lambda: _admin(request).update(account, data))))


async def r_admin_password(request):
    await _thread(lambda: _admin(request))
    data = await body(request)
    return _private(await _thread(lambda: _admin(request).set_password(request.path_params["account"], data)))


def r_admin_overview(request):
    return _private(_admin(request).overview())


def r_admin_now_playing(request):
    return _private({"now_playing": _admin(request).now_playing()})


def r_admin_activity(request):
    q = request.query_params
    return _private(_admin(request).activity(q.get("kind", "all"), _whole(q.get("limit", "50"), "limit"), q.get("before")))


def r_admin_jobs(request):
    return _private({"jobs": _admin(request).jobs(_whole(request.query_params.get("limit", "50"), "limit"))})


async def r_admin_settings(request):
    if request.method == "GET":
        return _private(await _thread(lambda: _admin(request).settings()))
    await _thread(lambda: _admin(request))
    data = await body(request)
    after = request.app.state.social.listening.after
    return _private(await _thread(lambda: after(lambda: _admin(request).change_settings(data))))


async def r_admin_navidrome_test(request):
    await _thread(lambda: _admin(request))
    data = await body(request)
    return _private(await _thread(lambda: _admin(request).test_navidrome(data)))


def r_admin_scan(request):
    return _private(_admin(request).scan(), 202)


def _whole(given: str, name: str) -> int:
    try:
        return int(given)
    except ValueError as e:
        raise ValueError(f"{name} must be a whole number") from e


def r_admin_avatar(request):
    return _private(_admin(request).remove_avatar(request.path_params["account"]))


def r_admin_sessions(request):
    a, account = _admin(request), request.path_params["account"]
    if request.method == "DELETE":
        return _private(a.end_sessions(account))
    return _private({"sessions": a.sessions(account)})


def r_admin_session(request):
    return _private(_admin(request).end_sessions(request.path_params["account"], request.path_params["id"]))


# Wrong passwords: 8 per client address per 10 minutes, then 429 until the window passes.
LOGIN_WINDOW, LOGIN_MAX_FAILS = 600.0, 8
_login_fails: "OrderedDict[str, list[float]]" = OrderedDict()  # least recently used first
_login_lock = threading.Lock()


LOGIN_TABLE_MAX = 10_000
# Wrong passwords per username: 10 per 15 minutes from any address, then that username waits. It doesn't depend on
# the client address, so rotating addresses (or a proxy that hides them) can't keep guessing one account.
ACCOUNT_WINDOW, ACCOUNT_MAX_FAILS = 900.0, 10
# Real usernames and made-up ones are kept apart with the same limit and the same reply: a flood of made-up names can
# only push out other made-up names (the real table holds at most one row per account), and a guesser can't tell
# which names exist from when the 429 comes.
_account_fails: "OrderedDict[str, list[float]]" = OrderedDict()
_unknown_fails: "OrderedDict[str, list[float]]" = OrderedDict()


def _recent(table: "OrderedDict[str, list[float]]", key: str, now: float, window: float) -> list[float]:
    fails = [t for t in table.get(key, []) if now - t < window]
    table[key] = fails
    table.move_to_end(key)
    # A hard bound at O(1) per request (Funnel puts us on the internet): drop the least recently seen keys.
    while len(table) > LOGIN_TABLE_MAX:
        table.popitem(last=False)
    return fails


def _recent_fails(ip: str, now: float) -> list[float]:
    return _recent(_login_fails, ip, now, LOGIN_WINDOW)


def _name_session(request, account: str, token: str) -> None:
    """List a new session under the name of the device this request came from, and log the sign-in."""
    store, device = Store(), device_name(request.headers.get("user-agent", ""))
    try:
        store.touch(account, token, device)
    except sqlite3.Error:  # it gives up quickly on a busy database; the person is signed in all the same
        logger.warning("could not record a new session's device", exc_info=True)
    store.note("sign_in", account, detail=device)


def _session_after_password(request, account: str, stamp: str | None, password: str) -> str | None:
    """A token for someone whose password was right; it opens their history too when that is encrypted. `stamp` is Store.login_stamp from before the check: when it has
    changed since, the password was reset or the account deleted meanwhile, and there is no session."""
    store = Store()
    try:
        token = store.new_session(account, sealed.unlock(store.db, account, password))
    except sealed.WrongPassword:
        if store.login_stamp(account) != stamp:
            return None
        raise sealed.Refused("Your listening history is encrypted with your earlier password, and this one was set without"
                             " it. Ask the person who runs this server to set your earlier password again") from None
    except sealed.Locked:  # encrypted, or given a new key, since the password was checked
        return None
    except AccountDisabled:
        store.note("sign_in_blocked", account)
        raise
    if store.login_stamp(account) != stamp:
        store.end_session(token)
        return None
    _name_session(request, account, token)
    return token


TOO_MANY = "too many wrong passwords; try again in a few minutes"


def _take_try(ip: str, names: "OrderedDict[str, list[float]]", username: str) -> tuple[float, str | None]:
    """(slot, why not). Every attempt takes a slot BEFORE the password is checked, so parallel guesses can't all slip
    under the limit; a correct password gives its slot back."""
    with _login_lock:
        now = time.time()
        fails = _recent_fails(ip, now)
        if len(fails) >= LOGIN_MAX_FAILS:
            return now, TOO_MANY
        tries = _recent(names, username, now, ACCOUNT_WINDOW)
        if len(tries) >= ACCOUNT_MAX_FAILS:
            return now, "too many wrong passwords for this username; try again in 15 minutes"
        fails.append(now)
        tries.append(now)
        return now, None


def _give_back_try(ip: str, names: "OrderedDict[str, list[float]]", username: str, slot: float) -> None:
    with _login_lock:
        for table, key in ((_login_fails, ip), (names, username)):
            with contextlib.suppress(ValueError):
                table.get(key, []).remove(slot)


class TooManyTries(Exception):
    """Wrong passwords ran out for now: 429."""


def _own_password(request, password) -> str | None:
    """The person signed in here typed their password again, and it is right: Store.login_stamp from before the check.
    A wrong one counts like a wrong password at sign-in."""
    store, account = Store(), request.state.account
    if request.state.scope != "owner" or not store.has_session(_extract_token(request.headers, request.query_params)):
        raise Conflict("Sign in with your username and password first")
    username, stamp, ip = store.login_for(account), store.login_stamp(account), client_ip(request)
    if username is None:
        raise Conflict("Sign in with your username and password first")
    slot, refused = _take_try(ip, _account_fails, username)
    if refused:
        raise TooManyTries(refused)
    if store.check_login(username, password) != account:
        store.note("sign_in_failed", account)
        raise sealed.WrongPassword
    _give_back_try(ip, _account_fails, username, slot)
    return stamp


async def r_login(request):
    """Username + password -> a session token for this device. 401 on a wrong pair, 429 when rate-limited."""
    data = await body(request)
    ip = client_ip(request)
    username, password = data.get("username"), data.get("password")
    if not isinstance(username, str) or not isinstance(password, str):
        return JSONResponse({"error": "username and password are required"}, 400)
    has_user = await _thread(lambda: Store().has_username(username))
    owner_of = await _thread(lambda: Store().account_for_username(username))
    stamp = await _thread(lambda: Store().login_stamp(owner_of))
    account = username.strip().lower()[:64]
    names = _account_fails if has_user else _unknown_fails
    slot, refused = _take_try(ip, names, account)
    if refused:
        return JSONResponse({"error": refused}, 429)
    name = await _thread(lambda: Store().check_login(username, password))  # scrypt: off the event loop
    if not name:
        if has_user:  # what was typed is never kept: it may be a password in the wrong box
            await _thread(lambda: Store().note("sign_in_failed", owner_of))
        return JSONResponse({"error": "wrong username or password"}, 401)
    _give_back_try(ip, names, account, slot)
    token = await _thread(lambda: _session_after_password(request, name, stamp, password))
    if not token:
        return JSONResponse({"error": "wrong username or password"}, 401)
    return ok({"token": token, "account": name, "username": username.strip().lower()})


async def r_encryption(request):
    """Encrypt this person's listening history with their password, or open it for good again."""
    data = await body(request)
    on, password = data.get("on"), data.get("password")
    if not isinstance(on, bool) or not isinstance(password, str):
        raise ValueError("send on (true or false) and password")  # noqa: TRY004  (400 to the client)
    token = _extract_token(request.headers, request.query_params)

    def switch():
        stamp, store = _own_password(request, password), deck(request).store
        signed_out = 0
        if on:
            signed_out = sealed.turn_on(store, password, stamp, keep=token)
            request.app.state.social.jams.settle()  # a jam they are in stays off the disk from now on, whatever happens to the account
        else:
            sealed.turn_off(store, password, stamp)
        if on and store.account == OWNER:
            _rt(request).reset_visitor()
        _rt(request).feeds.forget(store.account)  # an agent's feed too: it was built from what this person played
        if signed_out:
            request.app.state.live.forget(store.account, keep=Store.session_key(token))
        return {"history_encrypted": on, "signed_out": signed_out}
    return ok(await _thread(switch))


async def r_my_password(request):
    """A new password for the one signed in here. Their other devices are signed out; an encrypted history stays."""
    data = await body(request)
    current, password = data.get("current"), data.get("password")
    if not isinstance(current, str) or not isinstance(password, str):
        raise ValueError("send current and password")  # noqa: TRY004  (400 to the client)
    token = _extract_token(request.headers, request.query_params)

    def change():
        stamp, store = _own_password(request, current), deck(request).store
        n = store.change_password(current, stamp, password, keep=token)
        request.app.state.live.forget(store.account, keep=Store.session_key(token))
        return {"ok": True, "signed_out": n}
    return ok(await _thread(change))


# QR pairing: a signed-in Mac app or web player shows a one-time code; a phone claims it for its own session on the
# same account. The code is 12 characters from _CODE_ALPHABET (~60 bits), lives 5 minutes, works once, and only its
# hash is stored. It signs in only to the account that made it, with the rights a password sign-in gives.
PAIR_TTL = 300.0


def _now() -> float:
    return time.time()  # tests move the clock here


def _quiet_codes() -> None:
    try:
        Store().drop_expired_codes(_now())
    except sqlite3.Error:
        logger.warning("could not remove an expired pairing code; the next start does", exc_info=True)
    finally:
        close_thread_conns()


def r_pair(request):
    """A pairing code for the signed-in account. Agents can't make one: that would turn an agent into a person."""
    if request.state.scope != "owner":
        raise PermissionError("only a signed-in person can pair a phone")
    code = "".join(secrets.choice(_CODE_ALPHABET) for _ in range(12))
    expires = _now() + PAIR_TTL
    Store().new_pair_code(request.state.account, code, expires, _now(), request.state.key)
    if request.state.key:  # it opens an encrypted history: gone from the disk as soon as it is no longer good
        timer = threading.Timer(PAIR_TTL + 0.1, _quiet_codes)
        timer.daemon = True
        timer.start()
    return ok({"code": code, "expires_in": int(PAIR_TTL), "expires_at": expires})


async def r_pair_claim(request):
    """Pairing code -> a new session token for the account that made it, like /api/login. 401 for a wrong, used or
    expired code; wrong codes count against the same per-address limit as wrong passwords (429)."""
    data = await body(request)
    given = _norm_code(data["code"][:64]) if isinstance(data.get("code"), str) else ""
    if not given:
        return JSONResponse({"error": "code is required"}, 400)
    ip = client_ip(request)
    with _login_lock:
        fails = _recent_fails(ip, time.time())
        if len(fails) >= LOGIN_MAX_FAILS:
            return JSONResponse({"error": "too many wrong codes; try again in a few minutes"}, 429)
        slot = time.time()
        fails.append(slot)

    def claim():
        store = Store()
        claimed = store.claim_session(given, _now())
        if claimed:
            _name_session(request, *claimed)
        return claimed and (*claimed, store.login_for(claimed[0]))

    claimed = await _thread(claim)  # with an encrypted history it cleans the files too: off the event loop
    if not claimed:
        return JSONResponse({"error": "this pairing code is wrong, used or expired. Show a new code on the device "
                                      "that is signed in, and scan it again"}, 401)
    with _login_lock, contextlib.suppress(ValueError):
        _login_fails.get(ip, []).remove(slot)
    account, token, username = claimed
    return ok({"token": token, "account": account, "username": username})


def r_remote(request):
    """The last visit through Tailscale, for the Mac app's Listen Anywhere screen. Owner only."""
    # Person accounts also get the "owner" scope; this is the Mac owner's view only.
    if request.state.scope != "owner" or request.state.account != OWNER:
        raise PermissionError("owner only")
    return ok({"last": _remote})


# First run: a fresh Docker install has no owner login and no shell, so a browser creates it. Only a server started
# with TAPEDECK_SETUP=open offers this, only until the owner has a login, only to a browser on the home network or
# tailnet, and only with the one-time code the server prints in its log at start. The code is what stops a stranger
# behind a reverse proxy (every visitor looks local there): only someone who can read the server's log has it.
_setup_lock = threading.Lock()
_TAILNET = ipaddress.ip_network("100.64.0.0/10")  # Tailscale (carrier-grade NAT range); not "private" to Python


def _from_home_network(request: Request) -> bool:
    # Tailscale Funnel delivers internet visitors from 127.0.0.1, marked with this header (ipn/ipnlocal/serve.go):
    # they are not on the home network, whatever their address looks like.
    if request.headers.get("tailscale-funnel-request"):
        return False
    host = _unwrap_ip(request.client.host if request.client else "")
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return False
    return ip.is_private or ip.is_loopback or ip.is_link_local or (ip.version == 4 and ip in _TAILNET)


def _setup_needed(store: Store) -> bool:
    return os.environ.get("TAPEDECK_SETUP") == "open" and store.login_for(OWNER) is None


_CODE_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"  # no 0/O or 1/I: it's read from a log and typed by hand


def _code_path() -> Path:
    return config.data_dir() / "setup-code"


def _norm_code(code: str) -> str:
    return "".join(ch for ch in code.upper() if ch.isalnum())


def setup_code() -> str | None:
    """The one-time first-run code (XXXX-XXXX-XXXX, ~60 bits), kept in <data>/setup-code (mode 600) until the owner
    login exists. None, and any old file removed, when setup is closed."""
    path = _code_path()
    with _setup_lock:
        if not _setup_needed(Store()):
            path.unlink(missing_ok=True)
            return None
        with contextlib.suppress(OSError):
            old = path.read_text().strip()
            if len(_norm_code(old)) == 12:
                return old
        raw = "".join(secrets.choice(_CODE_ALPHABET) for _ in range(12))
        code = f"{raw[:4]}-{raw[4:8]}-{raw[8:]}"
        try:
            path.unlink(missing_ok=True)  # an empty or damaged file: replace it
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "w") as f:
                f.write(code + "\n")
        except OSError as e:  # read-only data folder, a folder in the way: start anyway, setup stays closed
            print(f"First-run setup code could not be saved ({e}); fix {path} and restart", file=sys.stderr, flush=True)
            return None
        return code


def announce_setup_code() -> str | None:
    """At start: print the code where the owner will look (the container log), every start until it is used."""
    code = setup_code()
    if code:
        print(f"First-run setup code: {code}  (enter it on the Create login page)", file=sys.stderr, flush=True)
    return code


def r_setup_needed(request):
    return ok({"needed": _from_home_network(request) and _setup_needed(Store())})


async def r_setup(request):
    """Set the owner's username and password on first run; 409 once the owner has one. Returns a session token."""
    data = await body(request)
    username, password = data.get("username"), data.get("password")
    if not isinstance(username, str) or not isinstance(password, str):
        return JSONResponse({"error": "username and password are required"}, 400)
    if not _from_home_network(request):
        return JSONResponse({"error": "create the first login from a device on the same network as the server"}, 403)
    # No lockout on wrong codes: behind a proxy every visitor shares one address, so a limit would let a stranger lock
    # the owner out. The code has ~60 random bits and a wrong one costs no scrypt, so guessing it online is hopeless.
    given = _norm_code(data["code"]) if isinstance(data.get("code"), str) else ""

    def claim():
        if os.environ.get("TAPEDECK_SETUP") != "open":
            return "closed"
        path = _code_path()
        try:
            expected = _norm_code(path.read_text())
            code_file_exists = True
        except OSError:
            expected = ""
            code_file_exists = False
        if not (expected and given and hmac.compare_digest(given.encode(), expected.encode())):
            # Checked first: during active setup (code file present), a flood of wrong codes opens zero databases.
            if code_file_exists:
                return "bad code"
            return "bad code" if Store().login_for(OWNER) is None else "closed"
        store = Store()
        with _setup_lock:  # check and set together, so two first visitors can't both win
            if not _setup_needed(store):
                return "closed"
            try:
                recheck = _norm_code(path.read_text())
            except OSError:
                recheck = ""
            if not (recheck and given and hmac.compare_digest(given.encode(), recheck.encode())):
                return "bad code"
            store.set_login(OWNER, username, password)  # ValueError (bad name, short password) -> 400
            with contextlib.suppress(OSError):  # one use only; a file that won't go is removed at the next start
                path.unlink(missing_ok=True)
        token = store.new_session(OWNER)
        _name_session(request, OWNER, token)
        return token

    result = await run_in_threadpool(claim)  # scrypt: off the event loop
    if result == "closed":
        return JSONResponse({"error": "first-run setup is closed; sign in instead"}, 409)
    if result == "bad code":
        return JSONResponse({"error": "wrong setup code. Find it in the Tapedeck log (it says \"First-run setup "
                                      "code\"); if it isn't there, restart Tapedeck"}, 403)
    return ok({"token": result, "account": OWNER, "username": username.strip().lower()})


def r_logout(request):
    """Ends the session the request was made with (env tokens can't be ended this way)."""
    token = _extract_token(request.headers, request.query_params)
    request.app.state.live.forget_device(Store.session_key(token))
    store = Store(account=request.state.account)
    ended = store.end_session(token)
    sealed.signed_out(store, _rt(request).feeds)
    return ok({"ended": ended})


def r_health(request):
    out = {
        "ok": True,
        "name": "tapedeck",
        "version": __version__,
        "pieces": True,  # pieces: it has /api/hls
        "features": sorted(API_FEATURES),
    }
    if platform.system() == "Darwin":  # the phone app then says "Your Mac is asleep or off" when it can't reach us
        out["host"] = "mac"
    return ok(out)


# On a Chromebook no app runs around the server to look for a new version (player/desktop/src/update.rs does on Mac,
# Windows and Linux), so the web page asks here. site/chromebook.sh sets TAPEDECK_INSTALL; anywhere else this asks nobody.
RELEASE = "https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json"
_release = http_pool.TTLCache(1)


def _newer_release() -> str | None:
    def load():
        try:
            r = http_pool.fetch_limited(http_pool.thread_session("updates"), RELEASE, max_bytes=256 * 1024,
                                        proxies=config.proxies(), timeout=(3, 5))
            r.raise_for_status()
            v = str(r.json()["version"])
            return v if re.fullmatch(r"\d{1,4}(\.\d{1,4}){2}", v) else ""
        except (requests.RequestException, ValueError, KeyError, TypeError):
            return ""
    latest = _release.get_or_load("latest", lambda v: 6 * 3600 if v else 900, load)
    new, now = ([int(n) for n in re.findall(r"\d+", v)] for v in (latest, __version__))
    return latest if new > now else None


def r_update(request):
    if request.state.scope != "owner" or request.state.account != OWNER:  # who can open its Terminal
        raise PermissionError("owner only")
    return ok({"version": _newer_release() if os.environ.get("TAPEDECK_INSTALL") == "chromebook" else None})


# Devices listening: client address -> last time it fetched audio or reported a play. The Mac app shows the count
# ("Serving music · 2 devices listening"). Loopback is the Mac itself, not another device.
LISTEN_WINDOW = 600.0
_listening: dict[str, float] = {}
_listening_lock = threading.Lock()


def _is_loopback(host: str) -> bool:
    host = _unwrap_ip(host)
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return host == "localhost"


def note_listener(host: str, now: float) -> None:
    host = _unwrap_ip(host)
    if not host or host == "?" or _is_loopback(host):
        return
    with _listening_lock:
        _listening[host] = now
        for k in [k for k, t in _listening.items() if now - t > LISTEN_WINDOW]:
            del _listening[k]


def _note(request) -> None:
    note_listener(client_ip(request) if request.client else "", time.time())


def r_listeners(request):
    if request.state.scope != "owner" or request.state.account != OWNER:
        raise PermissionError("only the owner can see who is listening")
    now = time.time()
    with _listening_lock:
        n = sum(1 for t in _listening.values() if now - t <= LISTEN_WINDOW)
    return ok({"devices": n})


# ---- media proxies ---------------------------------------------------------------------------
_CONTENT_RANGE = re.compile(r"^bytes\s+(\d+)-(\d+)/(\d+)\Z", re.IGNORECASE)


def _header(hdrs, name: str) -> str | None:
    if name in hdrs:
        return hdrs[name]
    low = name.lower()
    for k, v in hdrs.items():
        if str(k).lower() == low:
            return v
    return None


def _is_full_range(content_range: str | None) -> bool:
    if not content_range:
        return False
    m = _CONTENT_RANGE.match(content_range.strip())
    if not m:
        return False
    start, end, total = int(m.group(1)), int(m.group(2)), int(m.group(3))
    return start == 0 and total > 0 and end == total - 1


class _ClosingStreamingResponse(StreamingResponse):
    """Guarantees `on_close()` runs synchronously when the ASGI response ends or disconnects (even on Uvicorn
    ASGI 2.3 pre-first-chunk disconnects where Starlette cancels without entering the body iterator)."""

    def __init__(self, content, on_close, **kwargs):
        super().__init__(content, **kwargs)
        self._on_close = on_close

    async def __call__(self, scope, receive, send) -> None:
        try:
            await super().__call__(scope, receive, send)
        finally:
            self._on_close()


async def _read_on(chunks, limiter):
    """What `chunks` yields, each piece waited for on one of `limiter`'s threads instead of those everyone shares."""
    import anyio
    while (chunk := await anyio.to_thread.run_sync(next, chunks, None, limiter=limiter)) is not None:
        yield chunk


def _relay(up, status: int, media_type: str, headers: dict, decode: bool = False, limiter=None) -> Response:
    """Pass on the body of `up` as it arrives, and close it when the player stops listening."""
    close_lock = threading.Lock()
    closed = False

    def close_up() -> None:
        nonlocal closed
        with close_lock:
            if closed:
                return
            closed = True
        with contextlib.suppress(Exception):
            up.close()

    def chunks():
        try:
            yield from _stream_chunks(up, decode=decode)
        finally:
            close_up()

    return _ClosingStreamingResponse(_read_on(chunks(), limiter) if limiter else chunks(), close_up, status_code=status, media_type=media_type, headers=headers)


STREAM_SLOTS = 40  # songs being opened at a time


async def r_stream(request):
    import anyio

    # That can wait for YouTube, or for a network drive that hangs, so songs have threads of their own like covers (r_cover).
    return await anyio.to_thread.run_sync(_open_stream, request, limiter=request.app.state.stream_slots)


def _open_stream(request):
    vid = request.path_params["id"]
    _note(request)
    d, streams = deck(request), _rt(request).streams
    player = hash((_extract_token(request.headers, request.query_params), vid))
    start = request.headers.get("range", "bytes=0-").startswith("bytes=0-")
    if not start and not streams.reading(player) and d.scope == "owner" and not music_drive_answers() and vid in d.log.owned():
        raise Unreachable("The drive with the music doesn't answer")  # this player has that file: YouTube's is another one
    kind, src = d.stream_source(vid)
    if kind == "file" and streams.reading(player):
        # The download landed while this player has the song from YouTube. The library's file is laid out differently, so
        # the rest must come from YouTube too. Only a player that starts over can change files, and does if YouTube fails
        # or its address has run out: a song that is on this disk waits for no lookup.
        if not start or streams.cached(vid):
            try:
                r = _from_youtube(request, vid, player, quick=start)
            except Exception:
                if not start:
                    raise
            else:
                if r.status_code < 400 or not start:
                    return r
        streams.note_reading(player, False)
    if kind == "file":
        try:
            with open(src, "rb") as f:  # FileResponse opens it only after it has promised the song
                st = os.fstat(f.fileno())
        except OSError:
            src = None
        else:
            r = FileResponse(src, media_type="audio/mp4", headers={"Cache-Control": "private, max-age=3600"},
                             stat_result=st)  # stat now, so the headers below exist to be removed
            for h in ("last-modified", "etag"):  # the file's mtime is its download time; nothing needs it
                if h in r.headers:
                    del r.headers[h]
            return r
    return _from_youtube(request, vid, player, src)


def _from_youtube(request, vid: str, player: int, src: str | None = None, quick: bool = False):
    """The song's bytes from YouTube, from the address `src` when it is known already. `quick`: give up on a YouTube that
    is silent after a few seconds, there is a file to play instead."""
    rt = _rt(request)
    is_default = rt is service.default_runtime()
    src = src or (service.resolve_stream(vid) if is_default else rt.streams.resolve(vid))
    # YouTube throttles a request with no Range header to playback speed (2.7 MB in 300 s, measured on a home server)
    # but serves `bytes=0-` at full speed (4.2 MB in 4 s). So always ask for a range; a whole-file request from
    # the client still gets a plain 200 back when upstream returns the complete range.
    whole = not request.headers.get("range")
    # identity: requests would otherwise offer gzip, and a compressed answer's byte ranges and lengths aren't the audio's.
    headers = {"User-Agent": config.UA, "Range": request.headers.get("range") or "bytes=0-", "Accept-Encoding": "identity"}
    http_get = _http_get if is_default else (rt.streams._http_get_fn or rt.covers.http_session().get)
    up = None
    for attempt in (0, 1):
        try:
            up = http_get(src, headers=headers, stream=True, timeout=(3, 5) if quick else 20, proxies=config.proxies())
        except (requests.ConnectionError, requests.Timeout):  # its host is gone: a new address can name another one
            if attempt == 1 or quick:
                raise
            src = service.resolve_stream(vid, fresh=True) if is_default else rt.streams.resolve(vid, fresh=True)
            continue
        if up.status_code >= 400 and up.status_code != 416 and attempt == 0:  # expired, bound elsewhere or broken: resolve once more
            up.close()
            src = service.resolve_stream(vid, fresh=True) if is_default else rt.streams.resolve(vid, fresh=True)
            continue
        if whole and up.status_code == 206 and not _is_full_range(_header(up.headers, "Content-Range")) and attempt == 0:
            # YouTube returned a truncated partial window (e.g. first ~1 MB): retry once with a fresh resolve.
            up.close()
            src = service.resolve_stream(vid, fresh=True) if is_default else rt.streams.resolve(vid, fresh=True)
            continue
        break
    if up.status_code == 416:
        cr = _header(up.headers, "Content-Range")
        up.close()
        out_416 = {"Accept-Ranges": "bytes"}
        if cr:
            out_416["Content-Range"] = cr
        return Response(status_code=416, headers=out_416)
    if up.status_code >= 400:
        up.close()
        if is_default:
            service.note_stream(False, f"audio fetch answered {up.status_code}")
        else:
            rt.streams.note_stream(False, f"audio fetch answered {up.status_code}")
        return ok({"error": f"YouTube refused the audio ({up.status_code}); the server's network may be blocked"}, 502)
    if is_default:
        service.note_stream(True)
    else:
        rt.streams.note_stream(True)
    rt.streams.note_reading(player)
    # Compressed anyway: requests decodes it, so the wire's lengths and ranges no longer describe the bytes we send.
    # A part of a compressed body can't be decoded on its own, so only a whole-file request can use one.
    encoded = (_header(up.headers, "Content-Encoding") or "identity").strip().lower() not in ("", "identity")
    if encoded and not whole:
        up.close()
        return ok({"error": "YouTube sent compressed audio for a part of the song; try again"}, 502)
    out = {}
    if not encoded:
        for k in ("Content-Length", "Content-Range"):
            v = _header(up.headers, k)
            if v is not None:
                out[k] = v
    out["Accept-Ranges"] = "none" if encoded else "bytes"
    status = up.status_code
    if whole and status == 206 and (encoded or _is_full_range(out.get("Content-Range"))):  # full file covered: answer as 200
        out.pop("Content-Range", None)
        status = 200
    if request.method == "HEAD":
        up.close()
        return Response(status_code=status, headers=out, media_type="audio/mp4")

    return _relay(up, status, "audio/mp4", out, decode=encoded)


# ---- the same song in pieces (hls.py), for players that start sooner that way -------------------
# "y" pieces are cut from YouTube's file and "f" pieces from the library's: a download that lands while the song plays
# is cut up differently, so a player goes on with the pieces its playlist named.
_hls_songs, _hls_blocks = hls.Shelf(hls.SONGS_KEPT), hls.Shelf(hls.BLOCKS_KEPT)


async def r_hls(request):
    import anyio
    return await anyio.to_thread.run_sync(_hls, request, limiter=request.app.state.stream_slots)


def _hls(request):
    vid, part = request.path_params["id"], request.path_params["part"]
    _note(request)
    d = deck(request)
    whole = f"/api/stream/{vid}" + (f"?{request.url.query}" if request.url.query else "")
    try:
        if part == "index.m3u8":
            kind, src = d.stream_source(vid)
            folder, song = "f", None
            if kind == "file":
                with contextlib.suppress(NotFound):  # gone just now: YouTube has it
                    song = _hls_file(src)
            if song is None:
                folder, song = "y", _hls_youtube(request, vid)
            text = song.playlist(folder, f"?{request.url.query}" if request.url.query else "")
            return Response(text, media_type="application/vnd.apple.mpegurl", headers={"Cache-Control": "private, max-age=3600"})
        folder, _, name = part.partition("/")
        if folder == "f":
            service.check_video_id(vid)
            src = d.scope == "owner" and music_drive_answers() and d.log.have(vid)  # as stream_source, without asking YouTube
            if not src:
                raise NotFound("that file is gone")
            song = _hls_file(src)
        elif folder == "y":
            service.check_video_id(vid)
            song = _hls_youtube(request, vid)
        else:
            raise NotFound("no such piece")
        if name == "init.mp4":
            data = song.init
        else:
            m = re.fullmatch(r"(\d{1,6})\.m4s", name)
            if not m or int(m[1]) >= len(song.lengths):
                raise NotFound("no such piece")
            try:
                data = song.piece(int(m[1]))
            except OSError as e:
                if folder == "f":
                    raise NotFound("that file is gone") from e
                raise
    except hls.Unsplittable:
        logger.info("%s can't be cut up; it plays whole", vid, exc_info=True)
        for shelf in (_hls_songs, _hls_blocks):  # YouTube may have another file of it by now
            shelf.drop(id(_rt(request)), vid)
        if part == "index.m3u8":
            return RedirectResponse(whole, 307)
        return ok({"error": "This song can't be played in pieces"}, 502)
    except _Refused as e:
        return ok({"error": str(e)}, 502)
    return Response(data, media_type="audio/mp4", headers={"Cache-Control": "private, max-age=3600"})


def _hls_file(path) -> hls.Song:
    try:
        st = os.stat(path)
        return _hls_songs.get((str(path), st.st_mtime_ns, st.st_size), lambda: hls.from_file(path))
    except OSError as e:
        raise NotFound("that file is gone") from e


class _Refused(Exception):
    """YouTube won't hand out this song's audio."""


def _hls_youtube(request, vid: str) -> hls.Song:
    rt = _rt(request)

    def read(start: int, end: int) -> bytes:
        return _hls_blocks.get((id(rt), vid, start, end), lambda: _youtube_bytes(rt, vid, start, end))
    return _hls_songs.get((id(rt), vid), lambda: hls.from_youtube(read))


def _youtube_bytes(rt, vid: str, start: int, end: int) -> bytes:
    """Bytes `start` to `end` (not in it) of YouTube's file of a song, with a new address when the known one is refused."""
    is_default = rt is service.default_runtime()
    resolve = service.resolve_stream if is_default else rt.streams.resolve
    note = service.note_stream if is_default else rt.streams.note_stream
    http_get = _http_get if is_default else (rt.streams._http_get_fn or rt.covers.http_session().get)
    headers = {"User-Agent": config.UA, "Range": f"bytes={start}-{end - 1}", "Accept-Encoding": "identity"}
    for attempt in (0, 1):
        src = resolve(vid, fresh=True) if attempt else resolve(vid)
        try:
            r = http_get(src, headers=headers, stream=True, timeout=20, proxies=config.proxies())
            try:
                status = r.status_code
                packed = (_header(r.headers, "Content-Encoding") or "identity").strip().lower() not in ("", "identity")
                if status in (200, 416) or (status == 206 and packed):  # not a refusal: another file, or no parts of it
                    raise hls.Unsplittable(f"YouTube doesn't give out those bytes ({status})")
                data = r.content if status == 206 else b""
            finally:
                r.close()
        except (requests.ConnectionError, requests.Timeout, requests.exceptions.ChunkedEncodingError):
            if attempt:
                raise
            continue
        if status == 206:
            note(True)
            return data
    note(False, f"audio fetch answered {status}")
    raise _Refused(f"YouTube refused the audio ({status}); the server's network may be blocked")


def _stream_chunks(up, size: int = 64 * 1024, decode: bool = False):
    """Forward upstream audio as soon as bytes arrive. requests' iter_content(N) calls urllib3's read(N),
    which blocks until a full N bytes accumulate; read1(N) yields the first TCP read right away so MP4
    headers (~3 KB) reach the player immediately instead of waiting for a full chunk. read1 hands over the
    wire's bytes as they are, so a compressed answer (`decode`) goes through iter_content, which decodes it."""
    raw = getattr(up, "raw", None)
    read1 = getattr(raw, "read1", None)
    if callable(read1) and not decode:
        while chunk := read1(size):
            yield chunk
        return
    yield from up.iter_content(size)


def _fetch_cover(u: str):
    return _http_get(u, headers={"User-Agent": config.UA}, timeout=15, proxies=config.proxies(),
                     allow_redirects=False, stream=True)


def _cover_disk_path(u: str) -> Path:
    return _DEFAULT_COVERS.disk_path(u)


def _cover_disk_read(u: str) -> tuple[bytes, str, str] | None:
    return _DEFAULT_COVERS.disk_read(u)


def _cover_disk_write(u: str, data: bytes) -> None:
    _DEFAULT_COVERS.disk_write(u, data)


def _cover_disk_prune(d: Path, keep: int = COVER_DISK_MAX) -> int:
    return _DEFAULT_COVERS.disk_prune(d, keep=keep)


def _cover(u: str, keep: Callable[[], bool]) -> tuple[bytes, str, str] | str:
    return _DEFAULT_COVERS.get(u, fetch_fn=_fetch_cover, keep=keep)


def _cover_for(rt, account: str) -> Callable[[str], tuple[bytes, str, str] | str]:
    """How this person's pictures are fetched. Whether one may stay on disk is asked when it has come, not before: they
    can encrypt their listening history meanwhile."""
    return partial(_cover if rt is service.default_runtime() else rt.covers.get,
                   keep=lambda: not Store(account=account).encrypted)


COVER_SLOTS = 24  # covers fetched from YouTube at a time: as many as the iPhone loads ahead when it opens Home


async def r_cover(request):
    """Fetches artwork on the server so the phone never talks to Google, and always hands out JPEG/PNG."""
    import anyio
    rt = _rt(request)
    size = max(60, min(int(request.query_params.get("s", 544)), 1200))
    u = _cover_url(request.query_params.get("u", ""), size)
    # A cover that isn't here yet can wait 15 s and more for YouTube. Those get threads of their own: every other
    # request but a song's shares AnyIO's 40 and must not run out of them.
    slots = None if await _thread(lambda: rt.covers.has(u)) else request.app.state.cover_slots
    return await anyio.to_thread.run_sync(_cover_response, request, rt, u, limiter=slots)


def _cover_response(request, rt, u):
    got = _cover_for(rt, request.state.account)(u)
    if isinstance(got, str):
        return ok({"error": got}, 502)
    data, ctype, etag = got
    headers = {"ETag": etag, "Cache-Control": "private, max-age=604800, immutable"}
    if request.headers.get("if-none-match") == etag:
        return Response(status_code=304, headers=headers)
    return Response(data, media_type=ctype, headers=headers)


def warm_covers(feed: dict, size: int = CARD_PX, rt=None) -> int:
    """The pictures of the owner's feed, at start."""
    rt = rt or service.default_runtime()
    return rt.covers.warm(feed, size=size, get_fn=_cover_for(rt, OWNER))


# ---- errors ----------------------------------------------------------------------------------
async def _thread(fn):
    import anyio
    return await anyio.to_thread.run_sync(fn)


def _err(status):
    async def handler(request, exc):
        return JSONResponse({"error": str(exc) or type(exc).__name__}, status)
    return handler


def _signed_out(request, exc):
    return JSONResponse({"error": "missing or wrong token"}, 401, headers={"WWW-Authenticate": "Bearer"})


def _needs_forget(request, exc):
    return JSONResponse({"error": str(exc), "needs": "forget_history"}, 409)


def _refused_picture(request, exc):
    return JSONResponse({"error": str(exc)}, exc.status)


def _upstream(request, exc):
    """Never a class name: people read this in an alert (owner saw "upstream: DownloadError" and read "download")."""
    logger.warning("upstream failure on %s: %s", request.url.path, config.scrub_proxy_secrets(str(exc))[:300])
    return JSONResponse({"error": "YouTube didn't answer. Try again in a moment."}, 502)


def _blocked(request, exc):
    rt = _rt(request)
    vid = request.path_params.get("id", "?")
    if rt is service.default_runtime():
        service.note_bot_check(vid)
    else:
        rt.streams.note_bot_check(vid)
    return JSONResponse({"error": str(exc), "blocked": True}, 503, headers={"Retry-After": "60"})


def _internal(request, exc):
    if _is_ytdlp_error(exc):
        return _upstream(request, exc)
    logger.exception("internal error", exc_info=exc)
    return JSONResponse({"error": "internal error"}, 500)


class _LazyMCP:
    """Mounts `agent.build_mcp()` lazily on the first `/mcp` request so normal server boot never imports MCP/pydantic.

    When attached to the outer ASGI lifespan's task group, the MCP sub-app's lifespan is entered and exited in one
    dedicated task inside that group so AnyIO cancel scopes always exit in the same task that entered them."""

    def __init__(self, runtime: service.Runtime | None = None):
        self._runtime = runtime
        self._mcp_app = None
        self._tg = None
        self._shutdown = None
        self._lock = None

    def attach(self, tg, shutdown, lock) -> None:
        self._tg = tg
        self._shutdown = shutdown
        self._lock = lock

    def detach(self) -> None:
        self._mcp_app = None
        self._tg = None
        self._shutdown = None
        self._lock = None

    async def _run_lifespan(self, mcp_app, shutdown, ready, err_box) -> None:
        try:
            async with mcp_app.router.lifespan_context(mcp_app):
                ready.set()
                await shutdown.wait()
        except Exception as exc:  # noqa: BLE001 — isolate MCP startup failure from root ASGI lifespan
            err_box.append(exc)
            ready.set()
        except BaseException as exc:
            err_box.append(exc)
            ready.set()
            raise

    @staticmethod
    def _build_app(runtime: service.Runtime | None = None):
        from .agent import build_mcp
        return build_mcp(runtime=runtime).streamable_http_app(
            streamable_http_path="/mcp", host="0.0.0.0", stateless_http=True, json_response=True,
        )

    def _build_for_runtime(self):
        if self._runtime is None or self._runtime is service.default_runtime():
            return self._build_app()
        return self._build_app(self._runtime)

    async def __call__(self, scope, receive, send) -> None:
        app = self._mcp_app
        if app is not None:
            await app(scope, receive, send)
            return
        import anyio
        tg, shutdown, lock = self._tg, self._shutdown, self._lock
        if tg is None or shutdown is None or lock is None:
            # Invoked without lifespan (e.g. direct ASGI transport): enter stateless lifespan for this call.
            mcp_app = await anyio.to_thread.run_sync(self._build_for_runtime)
            async with mcp_app.router.lifespan_context(mcp_app):
                await mcp_app(scope, receive, send)
            return
        async with lock:
            app = self._mcp_app
            if app is None:
                mcp_app = await anyio.to_thread.run_sync(self._build_for_runtime)
                if self._tg is not tg or shutdown.is_set():
                    async with mcp_app.router.lifespan_context(mcp_app):
                        await mcp_app(scope, receive, send)
                    return
                ready = anyio.Event()
                err_box: list[BaseException] = []
                tg.start_soon(self._run_lifespan, mcp_app, shutdown, ready, err_box)
                await ready.wait()
                if err_box:
                    raise err_box[0]
                self._mcp_app = mcp_app
                app = mcp_app
        await app(scope, receive, send)


def create_app(toks: dict[str, str] | None = None, prewarm: bool = True,
               runtime: service.Runtime | None = None, social: Social | None = None) -> Auth:
    import anyio

    from .social.routes import ROUTES as social_routes  # it uses this module's helpers
    toks = toks or tokens()
    rt = runtime if runtime is not None else service.default_runtime()
    lazy_mcp = _LazyMCP(runtime=rt)

    @contextlib.asynccontextmanager
    async def lifespan(app):
        service.reconcile_jobs()
        service.fail_interrupted_imports()  # a playlist-link import the last run left half done can't resume
        service.resume_imports(runtime=rt)  # a library import the last run left half done carries on
        Store().prune_xmatch()
        Store().prune_outside_cache()
        Store().drop_expired_codes(_now())
        discreet.follow(Store().db)
        sealed.clean_later(Store())
        for left in (config.data_dir() / "import-upload").glob("*.zip"):  # uploads a crash cut off
            left.unlink(missing_ok=True)
        if prewarm:  # build the owner's feed and get YouTube's visitor id in the background so the first play is fast
            def _prewarm_feed():
                d = Deck("owner", runtime=rt)
                try:
                    if d.store.locked:  # it can only be built once they sign in
                        return
                    feed = d.feed()
                finally:
                    d.close()
                warm_covers(feed, rt=rt)
            threading.Thread(target=lambda: _quiet(_prewarm_feed), daemon=True).start()
            threading.Thread(target=lambda: _quiet(stream._visitor), daemon=True).start()
        backrooms.drop_person_links()  # only the owner's account may keep a Backrooms link here
        stop = threading.Event()
        upkeep = [service.learn_hidden_albums(stop, rt),
                  backrooms.start_keepalive(stop),  # a phone's page can sleep while its song plays on
                  app.state.social.start(stop)]
        mcp_shutdown = anyio.Event()
        try:
            async with anyio.create_task_group() as tg:
                lazy_mcp.attach(tg, mcp_shutdown, anyio.Lock())
                try:
                    yield
                finally:
                    mcp_shutdown.set()
        finally:
            lazy_mcp.detach()
            stop.set()
            service.stop_imports()
            for thread in upkeep:
                thread.join(2)  # one that waits for the Backrooms keeps its connection and ends with the process
            close_all_thread_conns()
            # Into tapedeck.db, for whoever copies that file. SQLite does it at the last close, but resting threads keep theirs open.
            sealed.empty_log(Store())
            close_thread_conns()

    get = ["GET"]
    routes = [
        Route("/api/health", r_health, methods=get),
        Route("/api/login", r_login, methods=["POST"]),
        Route("/api/setup", r_setup_needed, methods=get),
        Route("/api/setup", r_setup, methods=["POST"]),
        Route("/api/logout", r_logout, methods=["POST"]),
        Route("/api/pair", r_pair, methods=["POST"]),
        Route("/api/pair/claim", r_pair_claim, methods=["POST"]),
        Route("/api/whoami", r_whoami, methods=get),
        Route("/api/admin/overview", r_admin_overview, methods=get),
        Route("/api/admin/now-playing", r_admin_now_playing, methods=get),
        Route("/api/admin/activity", r_admin_activity, methods=get),
        Route("/api/admin/jobs", r_admin_jobs, methods=get),
        Route("/api/admin/library/scan", r_admin_scan, methods=["POST"]),
        Route("/api/admin/settings", r_admin_settings, methods=["GET", "PATCH"]),
        Route("/api/admin/settings/navidrome/test", r_admin_navidrome_test, methods=["POST"]),
        Route("/api/admin/users", r_admin_users, methods=["GET", "POST"]),
        Route("/api/admin/users/{account}", r_admin_user, methods=["GET", "PATCH", "DELETE"]),
        Route("/api/admin/users/{account}/password", r_admin_password, methods=["POST"]),
        Route("/api/admin/users/{account}/avatar", r_admin_avatar, methods=["DELETE"]),
        Route("/api/admin/users/{account}/sessions", r_admin_sessions, methods=["GET", "DELETE"]),
        Route("/api/admin/users/{account}/sessions/{id}", r_admin_session, methods=["DELETE"]),
        Route("/api/status", r_status, methods=get),
        Route("/api/update", r_update, methods=get),
        Route("/api/listeners", r_listeners, methods=get),
        Route("/api/remote", r_remote, methods=get),
        Route("/api/search", r_search, methods=get),
        Route("/api/album/{id}", r_album, methods=get),
        Route("/api/lyrics/{id}", r_lyrics, methods=get),
        Route("/api/artist/{id}", r_artist, methods=get),
        Route("/api/playlist/{id}", r_playlist, methods=get),
        Route("/api/radio/{id}", r_radio, methods=get),
        Route("/api/track/{id}", r_track, methods=get),
        Route("/api/track/{id}/smart-repeat", r_smart_repeat, methods=get),
        Route("/api/spotify", r_spotify, methods=get),
        Route("/api/feed", r_feed, methods=get),
        Route("/api/library", r_library, methods=get),
        Route("/api/likes", r_likes, methods=get),
        Route("/api/dislikes", r_dislikes, methods=get),
        Route("/api/dislikes/{id}", r_undislike, methods=["DELETE"]),
        Route("/api/playlists/{pid}/items", r_playlist_items, methods=["GET", "POST"]),
        Route("/api/playlists/{pid}/items/{item:int}", r_playlist_item, methods=["PUT", "DELETE"]),
        Route("/api/playlists/{pid}", r_playlist_forget, methods=["DELETE"]),
        Route("/api/my/playlists", r_my_playlists, methods=["GET", "POST"]),
        Route("/api/my/playlists/import", r_my_playlist_import, methods=["POST"]),
        Route("/api/my/playlists/{pid}", r_my_playlist, methods=["GET", "PUT", "DELETE"]),
        Route("/api/my/import", r_my_import, methods=["GET", "POST"]),
        Route("/api/taste", r_taste, methods=get),
        Route("/api/taste/suggest", r_taste_suggest, methods=get),
        Route("/api/taste/seed", r_taste_seed, methods=["POST"]),
        Route("/api/taste/history", r_taste_history, methods=["GET", "DELETE"]),
        Route("/api/taste/exclusions", r_taste_exclusions, methods=["GET", "POST", "DELETE"]),
        Route("/api/taste/exclusions/{kind}/{target_id:path}", r_taste_exclusion_delete, methods=["DELETE"]),
        Route("/api/taste/blocklist", r_taste_blocklist, methods=["GET", "POST", "DELETE"]),
        Route("/api/taste/blocklist/{kind}/{key:path}", r_taste_block_delete, methods=["DELETE"]),
        Route("/api/flows", r_flows, methods=["GET", "POST"]),
        Route("/api/flows/{id}", r_flow, methods=["GET", "PUT", "DELETE"]),
        Route("/api/flows/{id}/refresh", r_flow_refresh, methods=["POST"]),
        Route("/api/flows/{id}/save", r_flow_save, methods=["POST"]),
        Route("/api/bridge", r_bridge, methods=["POST"]),
        Route("/api/bridge/seeds", r_bridge_seeds, methods=get),
        Route("/api/profile", r_profile, methods=["GET", "PUT"]),
        Route("/api/profile/password", r_my_password, methods=["POST"]),
        Route("/api/profile/avatar", r_my_avatar, methods=["PUT", "DELETE"]),
        Route("/api/avatars/{account}", r_avatar, methods=get),
        Route("/api/history", r_history, methods=["GET", "DELETE"]),
        Route("/api/history/{id:int}", r_history_entry, methods=["DELETE"]),
        Route("/api/recap", r_recap, methods=get),
        Route("/api/my/outside", r_outside, methods=get),
        Route("/api/autoplay/{id}", r_autoplay, methods=get),
        Route("/api/events", r_event, methods=["POST"]),
        Route("/api/private", r_rules, methods=["GET", "POST"]),
        Route("/api/private/check", r_private_check, methods=get),
        Route("/api/backrooms", r_backrooms, methods=["GET", "PUT", "PATCH", "DELETE"]),
        Route("/api/backrooms/now", r_backrooms_now, methods=["POST"]),
        Route("/api/audiobookshelf", r_audiobookshelf, methods=["GET", "PUT", "DELETE"]),
        Route("/api/books", r_books, methods=get),
        Route("/api/books/{id}", r_book, methods=get),
        Route("/api/podcasts/{id}", r_podcast, methods=get),
        Route("/api/books/{id}/cover", r_book_cover, methods=get),
        Route("/api/books/{id}/audio/{n:int}", r_book_audio, methods=get),
        Route("/api/books/{id}/place", r_book_place, methods=["POST"]),
        Route("/api/private/{id:int}", r_rule_delete, methods=["DELETE"]),
        Route("/api/privacy/settings", r_privacy_settings, methods=["GET", "PUT"]),
        Route("/api/privacy/encryption", r_encryption, methods=["PUT"]),
        Route("/api/privacy/visitor/reset", r_visitor_reset, methods=["POST"]),
        Route("/api/privacy/reset-taste", r_reset_taste, methods=["POST"]),
        Route("/api/export", r_export, methods=get),
        Route("/api/proxy", r_proxy, methods=["GET", "PUT"]),
        Route("/api/proxy/test", r_proxy_test, methods=["POST"]),
        Route("/api/permissions", r_permissions, methods=["GET", "PUT"]),
        Route("/api/check-stream", r_check_stream, methods=["POST"]),
        Route("/api/prefetch", r_prefetch, methods=["POST"]),
        Route("/api/jobs", r_jobs, methods=get),
        Route("/api/downloads", r_download, methods=["POST"]),
        Route("/api/jobs/{id:int}/undo", r_undo, methods=["POST"]),
        Route("/api/stream/{id}", r_stream, methods=get),
        Route("/api/hls/{id}/{part:path}", r_hls, methods=get),
        Route("/api/cover", r_cover, methods=get),
        *social_routes,
        Route("/mcp", lazy_mcp),
    ]
    app = Starlette(routes=routes, lifespan=lifespan,
                    middleware=[Middleware(_YtDlpErrorMiddleware)],
                    exception_handlers={
        PermissionError: _err(403), LookupError: _err(404), NotFound: _err(404), Conflict: _err(409),
        SignedOut: _signed_out, sealed.Refused: _err(409), sealed.NeedsForget: _needs_forget, TooManyTries: _err(429), avatar.Refused: _refused_picture, UsernameTaken: _err(409), ValueError: _err(400), Unreachable: _err(502), KeyError: _internal, IndexError: _internal, stream.Blocked: _blocked,
        requests.RequestException: _upstream})
    app.state.runtime = rt
    app.state.cover_slots = anyio.CapacityLimiter(COVER_SLOTS)
    app.state.stream_slots = anyio.CapacityLimiter(STREAM_SLOTS)
    app.state.live = Live()
    app.state.social = social or Social()
    app.mount("/", _CachedStaticFiles(directory=WEB, html=True), name="web")
    return Auth(_SelectiveGZip(app), toks)


def _quiet(fn):
    try:
        fn()
    except Exception:
        logger.exception("feed prewarm failed")


def _check_port(host: str, port: int) -> None:
    """Stop here when the port is taken. uvicorn asks for it only after the app has started, and starting closes the
    downloads and imports a stopped server left behind: a server that still runs would lose the ones it is busy with."""
    async def bind():
        (await asyncio.get_running_loop().create_server(asyncio.Protocol, host, port, start_serving=False)).close()
    try:
        asyncio.run(bind())
    except OSError as e:
        raise SystemExit(f"Tapedeck can't use port {port}: {e}") from None


def serve(host: str = "0.0.0.0", port: int = 4540) -> None:
    import uvicorn
    config.library()  # fail at start, not inside the download worker, if TAPEDECK_LIBRARY is unset
    _check_port(host, port)
    announce_setup_code()
    logging.basicConfig(level=logging.WARNING, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    # SIGTERM (systemd, launchd) waits at most this long for open streams; without it a playing song kept the
    # server up until the service manager killed it. Keep-alive outlasts a paused song so the next request reuses
    # the connection. No proxy_headers: uvicorn would put X-Forwarded-For in place of the caller's address, and
    # client_ip and _note_remote have to see who really connected before they trust that header.
    uvicorn.run(create_app(), host=host, port=port, access_log=False, log_level="warning", proxy_headers=False,
                timeout_keep_alive=65, timeout_graceful_shutdown=5)
