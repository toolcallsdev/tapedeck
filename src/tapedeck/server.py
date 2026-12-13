"""tapedeck's HTTP side: JSON API for client apps and the web UI, an audio/cover proxy, and MCP for agents.

People sign in with a username and password (`POST /api/login`, like Sonarr/Radarr) and get a session token.
Two bearer tokens from the env file also work: TAPEDECK_OWNER_TOKEN (you, scripts) and TAPEDECK_AGENT_TOKEN
(agents). /mcp always runs in agent scope, whichever token is used. Media players can't set headers, so
`?t=<token>` works too; access logging stays off so tokens never land in a log.
"""
import base64
import contextlib
import hashlib
import hmac
import http.cookiejar
import ipaddress
import json
import logging
import os
import platform
import re
import secrets
import sys
import threading
import time
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import requests
from requests.adapters import HTTPAdapter
from starlette.applications import Starlette
from starlette.concurrency import run_in_threadpool
from starlette.datastructures import Headers, QueryParams
from starlette.middleware import Middleware
from starlette.middleware.gzip import GZipMiddleware
from starlette.requests import Request
from starlette.responses import FileResponse, JSONResponse, Response, StreamingResponse
from starlette.routing import Route
from starlette.staticfiles import StaticFiles

from . import __version__, backrooms, config, exports, service, spotify, stream
from .models import Unreachable
from .service import BadRequest, Conflict, Deck, NotFound
from .store import OWNER, Store, close_all_thread_conns

logger = logging.getLogger("tapedeck")

WEB = Path(__file__).parent / "web"
COVER_HOSTS = re.compile(r"^https://(lh3\.googleusercontent\.com|yt3\.googleusercontent\.com|yt3\.ggpht\.com|"
                         r"i\.ytimg\.com|i\d?\.ytimg\.com|image-cdn-[a-z0-9-]+\.spotifycdn\.com|i\.scdn\.co)/")
_covers: "OrderedDict[str, tuple[bytes, str, str]]" = OrderedDict()
_covers_lock = threading.Lock()
_covers_inflight: dict[str, threading.Event] = {}
COVER_MAX_BYTES = 5 * 1024 * 1024
COVERS_KEPT = 400
CARD_PX = 300  # the size the web app asks for on Discover cards (app.js `cover(t)` and `pArt(t, 300)`)
_warming: set[str] = set()
_cover_failed: dict[str, float] = {}  # upstream cover URL -> when warming it last failed
COVER_RETRY = 3600
_HTTP: requests.Session | None = None
_HTTP_LOCK = threading.Lock()
_ORIG_REQUESTS_GET = requests.get


def _http_get(url: str, **kwargs):
    """Use the pooled Session in production; honor monkeypatched requests.get in tests."""
    if requests.get is not _ORIG_REQUESTS_GET:
        return requests.get(url, **kwargs)
    return _http_session().get(url, **kwargs)


class _YtDlpErrorMiddleware:
    """Translate yt_dlp DownloadError/ExtractorError to 502 without importing yt_dlp at startup."""

    def __init__(self, app):
        self.app = app

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        try:
            await self.app(scope, receive, send)
        except Exception as exc:
            if _is_ytdlp_error(exc):
                resp = _upstream(Request(scope, receive), exc)
                await resp(scope, receive, send)
                return
            raise


def _is_ytdlp_error(exc: BaseException) -> bool:
    """yt-dlp's DownloadError/ExtractorError or a subclass (GeoRestrictedError, UnsupportedError, ...), checked by
    class name so yt_dlp itself is never imported just to answer an error."""
    return any(c.__name__ in ("DownloadError", "ExtractorError") and c.__module__.startswith("yt_dlp")
               for c in type(exc).__mro__)


def _http_session() -> requests.Session:
    global _HTTP
    if _HTTP is None:
        with _HTTP_LOCK:
            if _HTTP is None:
                s = requests.Session()
                # Shared by every user and CDN: never keep or replay a cookie (tapedeck stays anonymous upstream).
                s.cookies.set_policy(http.cookiejar.DefaultCookiePolicy(allowed_domains=[]))
                adapter = HTTPAdapter(pool_connections=32, pool_maxsize=64)
                s.mount("https://", adapter)
                s.mount("http://", adapter)
                _HTTP = s
    return _HTTP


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
                resp.headers["Cache-Control"] = "no-cache"
        return resp


class _SelectiveGZip:
    """Compress JSON/HTML/CSS/JS while leaving /api/stream/* untouched so audio streams aren't buffered."""

    def __init__(self, app):
        self.app = app
        self.gzip = GZipMiddleware(app, minimum_size=500, compresslevel=6)

    async def __call__(self, scope, receive, send):
        if scope["type"] == "http" and scope.get("path", "").startswith("/api/stream/"):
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


def _db_who(given: str) -> tuple[str, str] | None:
    name = Store().account_for_token(given)
    return ("owner", name) if name else None


def who(headers: Headers, query: QueryParams, toks: dict[str, str]) -> tuple[str, str] | None:
    """(scope, account) for a request's token: the env owner/agent tokens, or a person's account token."""
    given = _extract_token(headers, query)
    if not given:
        return None
    return _env_who(given, toks) or _db_who(given)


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

    async def __call__(self, scope, receive, send):
        if scope["type"] == "http":
            path = scope["path"]
            is_mcp = path == "/mcp" or path.startswith("/mcp/")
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
                if path.startswith("/api/"):
                    _note_remote(scope)  # signed in: a scanner on a public address doesn't count as your phone
        await self.app(scope, receive, send)


def deck(request: Request) -> Deck:
    return Deck(request.state.scope, account=request.state.account)


async def body(request: Request) -> dict:
    try:
        data = await request.json()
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
    return ok(deck(request).search(q.get("q", ""), q.get("kind", "songs"), min(int(q.get("limit", 20)), 50)))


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


def r_spotify(request):
    name, tracks, truncated = spotify.fetch(request.query_params.get("link", ""))
    return ok({"name": name, "truncated": truncated, "tracks": [t.to_dict() for t in tracks]})


# ---- personal ------------------------------------------------------------------------------
def r_feed(request):
    feed = deck(request).feed(refresh=request.query_params.get("refresh") == "1")
    _warm_later(feed)  # usually all cached already (the build warmed them); a refresh brings new ones
    return ok(feed)


def r_library(request):
    return ok(deck(request).library(min(int(request.query_params.get("limit", 200)), 1000)))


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
        return ok(await _thread(lambda: deck(request).my_playlists()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).create_playlist(data.get("name"))), 201)


async def r_my_playlist(request):
    pid = request.path_params["pid"]
    if request.method == "GET":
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
    return ok(await _thread(lambda: deck(request).import_playlist(data.get("link"))), 201)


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
    if ctype == "application/json":
        raw = bytearray()
        async for chunk in request.stream():  # counted as it arrives: Content-Length can be missing or wrong
            raw += chunk
            if len(raw) > IMPORT_FILES_MAX:
                raise ValueError("Those files are too large to be a music library")
        # Decoding up to 200 MB and opening the zips inside is CPU work: off the event loop, with zero extra copy.
        return ok(await _thread(lambda: deck(request).import_library(_json_export(raw))), 201)
    tmp = config.data_dir() / "import-upload"
    tmp.mkdir(parents=True, exist_ok=True)
    path = tmp / f"{secrets.token_hex(8)}.zip"
    try:
        import anyio
        size = 0
        with path.open("wb") as f:
            async for chunk in request.stream():
                size += len(chunk)
                if size > IMPORT_MAX:
                    raise ValueError("That file is larger than 4 GB. In Google Takeout, leave out videos.")
                if chunk:
                    await anyio.to_thread.run_sync(f.write, chunk)
        if not size:
            raise ValueError("Choose the zip file your music service sent you")
        return ok(await _thread(lambda: deck(request).import_library(exports.Export.from_path(path))), 201)
    finally:
        path.unlink(missing_ok=True)  # everything needed is in the database once the import has started


def r_playlist_forget(request):
    return ok({"removed": deck(request).drop_playlist(request.path_params["pid"])})


def r_likes(request):
    return ok(deck(request).likes())


def r_taste(request):
    return ok(deck(request).taste())


async def r_taste_suggest(request):
    return ok(await _thread(lambda: deck(request).taste_suggest()))


async def r_taste_seed(request):
    data = await body(request)
    return ok(await _thread(lambda: deck(request).taste_seed(data.get("artists"))))


async def r_profile(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).profile()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).set_profile(data)))


def r_history(request):
    if request.method == "DELETE":
        return ok({"removed": deck(request).clear_history()})
    return ok(deck(request).history(min(int(request.query_params.get("limit", 50)), 500)))


def r_recap(request):
    q = request.query_params
    try:
        tz = int(q.get("tz", 0))
    except ValueError as e:
        raise ValueError("tz must be minutes, like JavaScript's getTimezoneOffset()") from e
    return ok(deck(request).recap(q.get("period", ""), tz))


def r_history_entry(request):
    return ok({"removed": deck(request).clear_history(int(request.path_params["id"]))})


def r_autoplay(request):
    q = request.query_params
    exclude = [v for v in (q.get("exclude") or "").split(",") if v]
    return ok(deck(request).autoplay(request.path_params["id"], exclude[:200], q.get("limit", 10)))


async def r_event(request):
    data = await body(request)
    _note(request)
    await _thread(lambda: deck(request).event(data.get("track") or {}, data.get("event", "")))
    return ok({"ok": True})


def _owner_scope(request) -> str:
    if request.state.scope != "owner":
        raise PermissionError("owner only")
    return request.state.account


async def r_backrooms(request):
    """The account's Backrooms link: the Mac app hands it over (PUT); nothing ever returns the token."""
    account = _owner_scope(request)
    if request.method == "GET":
        return ok(await _thread(lambda: backrooms.status(account)))
    if request.method == "DELETE":
        return ok(await _thread(lambda: backrooms.forget(account)))
    # The server's owner can read what is stored here: a person must not leave their Backrooms token with it.
    if account != OWNER:
        raise PermissionError("only the owner account can link Backrooms on this server")
    data = await body(request)
    return ok(await _thread(lambda: backrooms.adopt(account, data)))


async def r_backrooms_now(request):
    account = _owner_scope(request)
    data = await body(request)
    return ok(await _thread(lambda: backrooms.report(account, data.get("now"))))


def r_private_check(request):
    private = deck(request).private_check(request.query_params.get("video_id", ""))
    return JSONResponse({"private": private}, headers={"Cache-Control": "no-store"})


async def r_rules(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).rules()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).add_rule(data.get("kind", ""), data.get("key", ""), data.get("ref"),
                                                          data.get("label"))), 201)


async def r_permissions(request):
    if request.method == "GET":
        return ok(await _thread(lambda: deck(request).permissions()))
    data = await body(request)
    return ok(await _thread(lambda: deck(request).set_permissions(data)))


async def r_prefetch(request):
    data = await body(request)
    return ok({"queued": await _thread(lambda: deck(request).prefetch(data.get("video_ids")))}, 202)


def r_check_stream(request):
    deck(request)._owner_only("the stream check")
    ok_, detail = service.check_stream()
    if not ok_:
        service.note_stream(False, detail)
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
    return ok(deck(request).status())


def r_whoami(request):
    return ok({"scope": request.state.scope, "account": request.state.account,
               "username": Store().login_for(request.state.account) if request.state.scope == "owner" else None,
               "permissions": deck(request).permissions()})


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


async def r_login(request):
    """Username + password -> a session token for this device. 401 on a wrong pair, 429 when rate-limited."""
    data = await body(request)
    ip = client_ip(request)
    username, password = data.get("username"), data.get("password")
    if not isinstance(username, str) or not isinstance(password, str):
        return JSONResponse({"error": "username and password are required"}, 400)
    # Every attempt takes a slot BEFORE the password is checked, so parallel guesses can't all slip under the limit;
    # a correct password gives its slot back.
    has_user = await _thread(lambda: Store().has_username(username))
    account = username.strip().lower()[:64]
    names = _account_fails if has_user else _unknown_fails
    with _login_lock:
        now = time.time()
        fails = _recent_fails(ip, now)
        if len(fails) >= LOGIN_MAX_FAILS:
            return JSONResponse({"error": "too many wrong passwords; try again in a few minutes"}, 429)
        tries = _recent(names, account, now, ACCOUNT_WINDOW)
        if len(tries) >= ACCOUNT_MAX_FAILS:
            return JSONResponse({"error": "too many wrong passwords for this username; try again in 15 minutes"}, 429)
        slot = now
        fails.append(slot)
        tries.append(slot)
    name = await _thread(lambda: Store().check_login(username, password))  # scrypt: off the event loop
    if not name:
        return JSONResponse({"error": "wrong username or password"}, 401)
    with _login_lock:
        for table, key in ((_login_fails, ip), (names, account)):
            with contextlib.suppress(ValueError):
                table.get(key, []).remove(slot)
    token = await _thread(lambda: Store().new_session(name))
    return ok({"token": token, "account": name, "username": username.strip().lower()})


# QR pairing: a signed-in Mac app or web player shows a one-time code; a phone claims it for its own session on the
# same account. The code is 12 characters from _CODE_ALPHABET (~60 bits), lives 5 minutes, works once, and only its
# hash is stored. It signs in only to the account that made it, with the rights a password sign-in gives.
PAIR_TTL = 300.0


def _now() -> float:
    return time.time()  # tests move the clock here


def r_pair(request):
    """A pairing code for the signed-in account. Agents can't make one: that would turn an agent into a person."""
    if request.state.scope != "owner":
        raise PermissionError("only a signed-in person can pair a phone")
    code = "".join(secrets.choice(_CODE_ALPHABET) for _ in range(12))
    expires = _now() + PAIR_TTL
    Store().new_pair_code(request.state.account, code, expires, _now())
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
    store = Store()
    account = store.claim_pair_code(given, _now())
    if not account:
        return JSONResponse({"error": "this pairing code is wrong, used or expired. Show a new code on the device "
                                      "that is signed in, and scan it again"}, 401)
    with _login_lock, contextlib.suppress(ValueError):
        _login_fails.get(ip, []).remove(slot)
    return ok({"token": store.new_session(account), "account": account, "username": store.login_for(account)})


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
        return store.new_session(OWNER)

    result = await run_in_threadpool(claim)  # scrypt: off the event loop
    if result == "closed":
        return JSONResponse({"error": "first-run setup is closed; sign in instead"}, 409)
    if result == "bad code":
        return JSONResponse({"error": "wrong setup code. Find it in the Tapedeck log (it says \"First-run setup "
                                      "code\"); if it isn't there, restart Tapedeck"}, 403)
    return ok({"token": result, "account": OWNER, "username": username.strip().lower()})


def r_logout(request):
    """Ends the session the request was made with (env tokens can't be ended this way)."""
    return ok({"ended": Store().end_session(_extract_token(request.headers, request.query_params))})


def r_health(request):
    out = {"ok": True, "name": "tapedeck", "version": __version__}
    if platform.system() == "Darwin":  # the phone app then says "Your Mac is asleep or off" when it can't reach us
        out["host"] = "mac"
    return ok(out)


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


def r_stream(request):
    vid = request.path_params["id"]
    _note(request)
    kind, src = deck(request).stream_source(vid)
    if kind == "file":
        try:
            st = os.stat(src)
        except FileNotFoundError:
            kind, src = "url", service.resolve_stream(vid)
        else:
            r = FileResponse(src, media_type="audio/mp4", headers={"Cache-Control": "private, max-age=3600"},
                             stat_result=st)  # stat now, so the headers below exist to be removed
            for h in ("last-modified", "etag"):  # the file's mtime is its download time; nothing needs it
                if h in r.headers:
                    del r.headers[h]
            return r
    # YouTube throttles a request with no Range header to playback speed (2.7 MB in 300 s, measured on a home server)
    # but serves `bytes=0-` at full speed (4.2 MB in 4 s). So always ask for a range; a whole-file request from
    # the client still gets a plain 200 back when upstream returns the complete range.
    whole = not request.headers.get("range")
    # identity: requests would otherwise offer gzip, and a compressed answer's byte ranges and lengths aren't the audio's.
    headers = {"User-Agent": config.UA, "Range": request.headers.get("range") or "bytes=0-", "Accept-Encoding": "identity"}
    up = None
    for attempt in (0, 1):
        up = _http_get(src, headers=headers, stream=True, timeout=20, proxies=config.proxies())
        if up.status_code in (403, 410) and attempt == 0:  # expired or bound elsewhere: resolve once more
            up.close()
            src = service.resolve_stream(vid, fresh=True)
            continue
        if whole and up.status_code == 206 and not _is_full_range(_header(up.headers, "Content-Range")) and attempt == 0:
            # YouTube returned a truncated partial window (e.g. first ~1 MB): retry once with a fresh resolve.
            up.close()
            src = service.resolve_stream(vid, fresh=True)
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
        service.note_stream(False, f"audio fetch answered {up.status_code}")
        return ok({"error": f"YouTube refused the audio ({up.status_code}); the server's network may be blocked"}, 502)
    service.note_stream(True)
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
            yield from _stream_chunks(up, decode=encoded)
        finally:
            close_up()

    return _ClosingStreamingResponse(chunks(), close_up, status_code=status, media_type="audio/mp4", headers=out)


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
    d = config.data_dir() / "covers"
    h = hashlib.sha256(u.encode()).hexdigest()[:32]
    return d / h


def _cover_disk_read(u: str) -> tuple[bytes, str, str] | None:
    p = _cover_disk_path(u)
    try:
        raw = p.read_bytes()
    except OSError:
        return None
    if raw[:3] == b"\xff\xd8\xff":
        ctype = "image/jpeg"
    elif raw[:4] == b"\x89PNG":
        ctype = "image/png"
    else:
        return None
    with contextlib.suppress(OSError):
        if time.time() - p.stat().st_mtime > 3600:
            os.utime(p, None)
    etag = f'"{hashlib.sha256(raw).hexdigest()[:16]}"'
    return raw, ctype, etag


def _cover_disk_write(u: str, data: bytes) -> None:
    p = _cover_disk_path(u)
    tmp = p.with_name(f"{p.name}.{threading.get_ident()}.tmp")
    try:
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp.write_bytes(data)
        tmp.replace(p)
    except OSError:
        with contextlib.suppress(OSError):
            tmp.unlink(missing_ok=True)
        return
    global _cover_disk_writes
    with _covers_lock:
        _cover_disk_writes += 1
        should_prune = (_cover_disk_writes % 50 == 0)
    if should_prune:
        _cover_disk_prune(p.parent)


COVER_DISK_MAX = 3000  # ~40 KB each: about 120 MB at most
_cover_disk_writes = 0
_COVER_TMP_STALE_SECS = 300


def _cover_disk_prune(d: Path, keep: int = COVER_DISK_MAX) -> int:
    """Keep the newest `keep` covers; the oldest go first. Also removes stale `.tmp` files (>5 min). Returns how many covers were removed."""
    try:
        entries = list(d.iterdir())
    except OSError:
        return 0
    now = time.time()
    stamped = []
    for f in entries:
        if f.suffix == ".tmp":
            with contextlib.suppress(OSError):
                if now - f.stat().st_mtime > _COVER_TMP_STALE_SECS:
                    f.unlink(missing_ok=True)
            continue  # another worker may still be writing fresh .tmp files
        with contextlib.suppress(OSError):  # gone since the listing (renamed, or pruned by another pass)
            stamped.append((f.stat().st_mtime, f))
    files = [f for _, f in sorted(stamped, key=lambda x: x[0])]
    gone = 0
    for f in files[: max(0, len(files) - keep)]:
        with contextlib.suppress(OSError):
            f.unlink()
            gone += 1
    return gone


def _cover_url(u: str, size: int) -> str:
    """The upstream URL for `u` at `size` px (JPEG, never WebP); ValueError for a host we don't proxy."""
    if not COVER_HOSTS.match(u):
        raise ValueError("cover host not allowed")
    u = re.sub(r"=w\d+-h\d+.*$", f"=w{size}-h{size}-l90-rj", u)
    u = u.replace("/vi_webp/", "/vi/").replace(".webp", ".jpg")
    if re.match(r"^https://i\d?\.ytimg\.com/vi/[^/?#]+/[^/?#.]+$", u):
        u += ".jpg"  # feed thumbnails sometimes come as ".../hq720" with no extension; YouTube 404s those
    return u


def _cover(u: str) -> tuple[bytes, str, str] | str:
    """(bytes, content type, ETag) for an upstream cover URL: from memory, the disk cache, or fetched once. One fetch
    per URL at a time; a second ask (a browser while the warm-up fetches it) waits for that one. An error line when
    the upstream has no usable image."""
    hit = None
    wait_ev = None
    owner = False
    while True:
        with _covers_lock:
            hit = _covers.get(u)
            if hit:
                _covers.move_to_end(u)
                break
            wait_ev = _covers_inflight.get(u)
            if wait_ev is None:
                wait_ev = threading.Event()
                _covers_inflight[u] = wait_ev
                owner = True
                break
        wait_ev.wait(timeout=16)
        wait_ev = None
    if hit:
        return hit
    try:
        disk_hit = _cover_disk_read(u)
        if disk_hit:
            data, ctype, etag = disk_hit
        else:
            r = _fetch_cover(u)
            try:
                ctype = r.headers.get("content-type", "").split(";")[0]
                if r.status_code != 200 or ctype not in ("image/jpeg", "image/png"):
                    return f"cover unavailable ({r.status_code} {ctype})"
                buf = bytearray()
                for chunk in r.iter_content(64 * 1024):
                    buf.extend(chunk)
                    if len(buf) > COVER_MAX_BYTES:
                        return "cover too large"
                data = bytes(buf)
            finally:
                r.close()
            etag = f'"{hashlib.sha256(data).hexdigest()[:16]}"'
            _cover_disk_write(u, data)
        with _covers_lock:
            _covers[u] = (data, ctype, etag)
            while len(_covers) > COVERS_KEPT:
                _covers.popitem(last=False)
        return data, ctype, etag
    finally:
        if owner:
            with _covers_lock:
                ev = _covers_inflight.pop(u, None)
            if ev:
                ev.set()


def r_cover(request):
    """Fetches artwork on the server so the phone never talks to Google, and always hands out JPEG/PNG."""
    size = max(60, min(int(request.query_params.get("s", 544)), 1200))
    got = _cover(_cover_url(request.query_params.get("u", ""), size))
    if isinstance(got, str):
        return ok({"error": got}, 502)
    data, ctype, etag = got
    headers = {"ETag": etag, "Cache-Control": "private, max-age=604800, immutable"}
    if request.headers.get("if-none-match") == etag:
        return Response(status_code=304, headers=headers)
    return Response(data, media_type=ctype, headers=headers)


_cover_pool: ThreadPoolExecutor | None = None


def _get_cover_pool() -> ThreadPoolExecutor:
    global _cover_pool
    with _covers_lock:
        if _cover_pool is None:
            _cover_pool = ThreadPoolExecutor(max_workers=4, thread_name_prefix="tapedeck-covers")
        return _cover_pool


def _claim_uncached_covers(feed: dict, size: int) -> list[str]:
    urls = []
    for s in feed.get("shelves") or []:
        for t in s.get("items") or []:
            c = t.get("cover")
            if c and COVER_HOSTS.match(c):
                u = _cover_url(c, size)
                with _covers_lock:
                    failed = _cover_failed.get(u)
                    if u in _covers or u in _warming or (failed and time.monotonic() - failed < COVER_RETRY):
                        continue  # cached, being fetched, or failed lately (asked again after COVER_RETRY)
                    _warming.add(u)
                urls.append(u)
    return urls


def _warm_one_cover(u: str) -> bool:
    try:
        ok_ = not isinstance(_cover(u), str)
    except requests.RequestException:
        ok_ = False
    try:
        with _covers_lock:
            if ok_:
                _cover_failed.pop(u, None)
            else:
                _cover_failed[u] = time.monotonic()
                if len(_cover_failed) > 2000:  # bounded: forget the oldest half
                    for k in sorted(_cover_failed, key=_cover_failed.get)[:1000]:
                        _cover_failed.pop(k, None)
        return ok_
    finally:
        with _covers_lock:
            _warming.discard(u)


def warm_covers(feed: dict, size: int = CARD_PX) -> int:
    """Fetch a feed's card covers into the cache before a browser asks. A browser opens at most 6 connections to
    the server, and a first Discover asks for ~70 covers; while those are fetched upstream the song you tap waits
    behind them (measured 2026-12-08, fresh server: first sound 2.7-3.9 s, 0.87 s with covers blocked).
    Returns how many were fetched now."""
    urls = _claim_uncached_covers(feed, size)
    if not urls:
        return 0
    pool = _get_cover_pool()
    futs = [pool.submit(_warm_one_cover, u) for u in urls]
    return sum(f.result() for f in futs)


def _warm_later(feed: dict) -> None:
    urls = _claim_uncached_covers(feed, CARD_PX)
    if not urls:
        return
    pool = _get_cover_pool()
    for u in urls:
        pool.submit(_quiet, lambda u=u: _warm_one_cover(u))


# ---- errors ----------------------------------------------------------------------------------
async def _thread(fn):
    import anyio
    return await anyio.to_thread.run_sync(fn)


def _err(status):
    async def handler(request, exc):
        return JSONResponse({"error": str(exc) or type(exc).__name__}, status)
    return handler


def _upstream(request, exc):
    """Never a class name: people read this in an alert (owner saw "upstream: DownloadError" and read "download")."""
    logger.warning("upstream failure on %s: %s", request.url.path, str(exc)[:300])
    return JSONResponse({"error": "YouTube didn't answer for this song. Try again in a moment."}, 502)


def _blocked(request, exc):
    service.note_bot_check(request.path_params.get("id", "?"))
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

    def __init__(self):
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
    def _build_app():
        from .agent import build_mcp
        return build_mcp().streamable_http_app(
            streamable_http_path="/mcp", host="0.0.0.0", stateless_http=True, json_response=True,
        )

    async def __call__(self, scope, receive, send) -> None:
        app = self._mcp_app
        if app is not None:
            await app(scope, receive, send)
            return
        import anyio
        tg, shutdown, lock = self._tg, self._shutdown, self._lock
        if tg is None or shutdown is None or lock is None:
            # Invoked without lifespan (e.g. direct ASGI transport): enter stateless lifespan for this call.
            mcp_app = await anyio.to_thread.run_sync(self._build_app)
            async with mcp_app.router.lifespan_context(mcp_app):
                await mcp_app(scope, receive, send)
            return
        async with lock:
            app = self._mcp_app
            if app is None:
                mcp_app = await anyio.to_thread.run_sync(self._build_app)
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


def create_app(toks: dict[str, str] | None = None, prewarm: bool = True) -> Auth:
    toks = toks or tokens()
    lazy_mcp = _LazyMCP()

    @contextlib.asynccontextmanager
    async def lifespan(app):
        import anyio
        service.reconcile_jobs()
        service.fail_interrupted_imports()  # a playlist-link import the last run left half done can't resume
        service.resume_imports()  # a library import the last run left half done carries on
        Store().prune_xmatch()
        for left in (config.data_dir() / "import-upload").glob("*.zip"):  # uploads a crash cut off
            left.unlink(missing_ok=True)
        if prewarm:  # build the owner's feed and get YouTube's visitor id in the background so the first play is fast
            threading.Thread(target=lambda: _quiet(lambda: warm_covers(Deck("owner").feed())), daemon=True).start()
            threading.Thread(target=lambda: _quiet(stream._visitor), daemon=True).start()
        backrooms.drop_person_links()  # only the owner's account may keep a Backrooms link here
        stop = threading.Event()
        backrooms.start_keepalive(stop)  # a phone's page can sleep while its song plays on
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
            close_all_thread_conns()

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
        Route("/api/status", r_status, methods=get),
        Route("/api/listeners", r_listeners, methods=get),
        Route("/api/remote", r_remote, methods=get),
        Route("/api/search", r_search, methods=get),
        Route("/api/album/{id}", r_album, methods=get),
        Route("/api/lyrics/{id}", r_lyrics, methods=get),
        Route("/api/artist/{id}", r_artist, methods=get),
        Route("/api/playlist/{id}", r_playlist, methods=get),
        Route("/api/radio/{id}", r_radio, methods=get),
        Route("/api/track/{id}", r_track, methods=get),
        Route("/api/spotify", r_spotify, methods=get),
        Route("/api/feed", r_feed, methods=get),
        Route("/api/library", r_library, methods=get),
        Route("/api/likes", r_likes, methods=get),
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
        Route("/api/profile", r_profile, methods=["GET", "PUT"]),
        Route("/api/history", r_history, methods=["GET", "DELETE"]),
        Route("/api/history/{id:int}", r_history_entry, methods=["DELETE"]),
        Route("/api/recap", r_recap, methods=get),
        Route("/api/autoplay/{id}", r_autoplay, methods=get),
        Route("/api/events", r_event, methods=["POST"]),
        Route("/api/private", r_rules, methods=["GET", "POST"]),
        Route("/api/private/check", r_private_check, methods=get),
        Route("/api/backrooms", r_backrooms, methods=["GET", "PUT", "DELETE"]),
        Route("/api/backrooms/now", r_backrooms_now, methods=["POST"]),
        Route("/api/private/{id:int}", r_rule_delete, methods=["DELETE"]),
        Route("/api/permissions", r_permissions, methods=["GET", "PUT"]),
        Route("/api/check-stream", r_check_stream, methods=["POST"]),
        Route("/api/prefetch", r_prefetch, methods=["POST"]),
        Route("/api/jobs", r_jobs, methods=get),
        Route("/api/downloads", r_download, methods=["POST"]),
        Route("/api/jobs/{id:int}/undo", r_undo, methods=["POST"]),
        Route("/api/stream/{id}", r_stream, methods=get),
        Route("/api/cover", r_cover, methods=get),
        Route("/mcp", lazy_mcp),
    ]
    app = Starlette(routes=routes, lifespan=lifespan,
                    middleware=[Middleware(_YtDlpErrorMiddleware)],
                    exception_handlers={
        PermissionError: _err(403), LookupError: _err(404), NotFound: _err(404), Conflict: _err(409),
        ValueError: _err(400), Unreachable: _err(502), KeyError: _internal, IndexError: _internal, stream.Blocked: _blocked,
        requests.RequestException: _upstream})
    app.mount("/", _CachedStaticFiles(directory=WEB, html=True), name="web")
    return Auth(_SelectiveGZip(app), toks)


def _quiet(fn):
    try:
        fn()
    except Exception:
        logger.exception("feed prewarm failed")


def serve(host: str = "0.0.0.0", port: int = 4540) -> None:
    import uvicorn
    config.library()  # fail at start, not inside the download worker, if TAPEDECK_LIBRARY is unset
    announce_setup_code()
    logging.basicConfig(level=logging.WARNING, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    # SIGTERM (systemd, launchd) waits at most this long for open streams; without it a playing song kept the
    # server up until the service manager killed it. Keep-alive outlasts a paused song so the next request reuses
    # the connection.
    uvicorn.run(create_app(), host=host, port=port, access_log=False, log_level="warning",
                timeout_keep_alive=65, timeout_graceful_shutdown=5)
