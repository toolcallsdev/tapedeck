"""Resolve a YouTube Music track to its raw audio file URL. No ad pipeline is involved."""
import logging
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from http.cookiejar import DefaultCookiePolicy
from urllib.parse import parse_qs, urlparse

import requests
from requests.adapters import HTTPAdapter
from urllib3.connection import HTTPConnection, HTTPSConnection
from urllib3.connectionpool import HTTPConnectionPool, HTTPSConnectionPool
from urllib3.exceptions import ConnectTimeoutError, NewConnectionError

try:
    from urllib3.exceptions import NameResolutionError
except ImportError:  # urllib3 1.x
    NameResolutionError = None

from . import config, http_pool
from .library import FORMAT
from .models import Unreachable

BLOCKED_MESSAGE = ("YouTube is blocking the server's connection right now. It's switching to another one; "
                   "try again in a minute.")


class Blocked(Exception):
    """YouTube asks this server to "confirm you're not a bot": its network exit is flagged. Other player clients
    don't help (measured 2026-11-03: android_vr, tv_simply, web_safari, mweb, web_embedded and tv all lack the m4a
    without a sign-in), so the cure is another VPN exit."""

    def __init__(self):
        super().__init__(BLOCKED_MESSAGE)


class Gone(LookupError):
    """This one video can't be had: it was taken down, made private, or needs a signed-in adult."""


def _bot_check(reason: str) -> bool:
    """YouTube doubts the server ("Sign in to confirm you're not a bot"), not one song ("Sign in to confirm your age")."""
    return "not a bot" in reason or ("Sign in to confirm" in reason and "confirm your age" not in reason)


def classify(e: Exception) -> Exception:
    """yt-dlp's error as Blocked, Gone, or itself."""
    msg = str(e)
    if _bot_check(msg):
        return Blocked()
    if "confirm your age" in msg:
        return Gone("This song is age-restricted on YouTube, so it can't be played here.")
    if any(w in msg for w in ("Video unavailable", "This video is unavailable", "has been removed", "Private video")):
        return Gone("This song isn't on YouTube anymore.")
    return e


logger = logging.getLogger("tapedeck")

# ---- fast path: one innertube player call ------------------------------------------------------
# Measured 2026-11-04: yt-dlp takes 1.8-2.3 s for a never-played song (watch page ~1 s, /next ~0.7 s,
# player ~0.6 s, HLS info ~0.2 s). Only the player answer carries the audio URL. Asking for it directly, with the
# same JS-free visionOS client yt-dlp itself picks here (yt-dlp 2026.10.26 `_base.py` INNERTUBE_CLIENTS['visionos']),
# takes 0.12-0.23 s and the m4a (itag 140) URL plays (206). Anything unexpected falls back to yt-dlp.
_VISION = {"clientName": "VISIONOS", "clientVersion": "1.02", "deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
           "userAgent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) "
                        "Version/26.0 Safari/605.1.15",
           "osName": "visionOS", "osVersion": "26.5.23O471", "hl": "en"}
PLAYER_URL = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false"
VISITOR_TTL = 3600
RESET_EVERY = 60  # seconds: while YouTube refuses every song, start over at most once a minute
TAIL_PROBE_TIMEOUT = 5.0
IPV6_CONNECT_TIMEOUT = 3.0
IPV6_READ_TIMEOUT = 10.0
_fast = {"session": None, "visitor": None, "at": 0.0, "gen": 0, "reset_at": 0.0}
_fast_lock = threading.Lock()
_tls = threading.local()


class _VisitorFlight:
    __slots__ = ("error", "event", "gen", "ok", "value")

    def __init__(self, gen: int):
        self.event = threading.Event()
        self.gen = gen
        self.ok = False
        self.value: str | None = None
        self.error: BaseException | None = None


_visitor_flight: _VisitorFlight | None = None


def _session() -> requests.Session:
    with _fast_lock:
        gen = _fast["gen"]
    prev = getattr(_tls, "gen", None)
    if prev is not None and prev != gen:
        http_pool.reset_thread_session("stream", cookies=False)
    s = http_pool.thread_session("stream", cookies=False)
    _tls.gen = gen
    return s


def force_reset_fast() -> None:
    """Unthrottled reset used when network settings (such as TAPEDECK_PROXY) change."""
    global _visitor_flight
    with _fast_lock:
        _fast["session"], _fast["visitor"], _fast["at"] = None, None, 0.0
        _fast["gen"] += 1
        _fast["reset_at"] = 0.0
        _visitor_flight = None


def test_proxy_connection(proxy_url: str | None, video_id: str = "dQw4w9WgXcQ") -> tuple[bool, str]:
    """Check whether YouTube Music audio is reachable through `proxy_url` (or directly if None) without touching global state."""
    proxies = {"http": proxy_url, "https": proxy_url} if proxy_url else None
    label = "via proxy" if proxy_url else "directly"
    s = requests.Session()
    try:
        r = s.get("https://music.youtube.com/", headers={"User-Agent": config.UA}, timeout=12, proxies=proxies)
        r.raise_for_status()
        m = re.search(r'"VISITOR_DATA":"([^"]+)"', r.text)
        if not m:
            return False, f"Connected {label}, but YouTube Music returned an unexpected page"
        vd = m.group(1)
        body = {"context": {"client": {**_VISION, "visitorData": vd}}, "videoId": video_id,
                "contentCheckOk": True, "racyCheckOk": True}
        headers = {"User-Agent": _VISION["userAgent"], "X-YouTube-Client-Name": "101", "X-YouTube-Client-Version": "1.02",
                   "X-Goog-Visitor-Id": vd, "Origin": "https://www.youtube.com"}
        pr = s.post(PLAYER_URL, json=body, headers=headers, timeout=12, proxies=proxies)
        pr.raise_for_status()
        j = pr.json()
        status = j.get("playabilityStatus") if isinstance(j, dict) else {}
        if not isinstance(status, dict) or status.get("status") != "OK":
            reason = " ".join(str(status.get(k) or "") for k in ("reason", "messages")) if isinstance(status, dict) else ""
            if _bot_check(reason):
                return False, "YouTube blocked this exit — try another proxy or VPN location"
            why = (reason.strip() or (status.get("status") if isinstance(status, dict) else None) or "unplayable")
            return False, f"YouTube refused playback {label}: {why[:120]}"
        return True, f"YouTube Music reachable {label}"
    except (requests.RequestException, ValueError, OSError) as e:
        msg = config.scrub_proxy_secrets(str(e), extra_url=proxy_url)
        return False, f"Connection failed {label}: {msg[:200]}"
    finally:
        s.close()


def reset_fast() -> None:
    """Forget the cached session and visitor id. 2026-12-12: a long-running server got only the first ~1 MB of every
    song while a fresh process on the same machine played in full, so a re-resolve after a refusal starts clean.
    Per-thread sessions drop and rebuild lazily on the next call for each worker thread. At most once a minute, so a
    refused server doesn't fetch the home page again for every song."""
    global _visitor_flight
    with _fast_lock:
        if _fast["reset_at"] and time.monotonic() - _fast["reset_at"] < RESET_EVERY:
            return
        _fast["session"], _fast["visitor"], _fast["at"] = None, None, 0.0
        _fast["gen"] += 1
        _fast["reset_at"] = time.monotonic()
        _visitor_flight = None


def _visitor(force: bool = False) -> str | None:
    """YouTube Music's anonymous visitor id, read from its home page once an hour (what the watch page gave yt-dlp)."""
    global _visitor_flight
    while True:
        with _fast_lock:
            if not force and _fast["visitor"] and time.time() - _fast["at"] < VISITOR_TTL:
                return _fast["visitor"]
            gen = _fast["gen"]
            flight = _visitor_flight
            if flight is None or flight.gen != gen or force:
                flight = _VisitorFlight(gen)
                _visitor_flight = flight
                owner = True
            else:
                owner = False
        if owner:
            try:
                resp = _session().get("https://music.youtube.com/", headers={"User-Agent": config.UA}, timeout=10,
                                      proxies=config.proxies())
                try:
                    html = resp.text
                finally:
                    close = getattr(resp, "close", None)
                    if callable(close):
                        close()
                m = re.search(r'"VISITOR_DATA":"([^"]+)"', html)
                visitor = m.group(1) if m else None
            except BaseException as e:
                with _fast_lock:
                    flight.ok = False
                    flight.error = e
                    if _visitor_flight is flight:
                        _visitor_flight = None
                    flight.event.set()
                raise
            with _fast_lock:
                if _fast["gen"] == gen:  # a reset during the fetch wins: this id came from the session it threw away
                    _fast["visitor"], _fast["at"] = visitor, time.time()
                flight.ok = True
                flight.value = visitor
                if _visitor_flight is flight:
                    _visitor_flight = None
                flight.event.set()
            return visitor
        flight.event.wait()
        if flight.ok:
            return flight.value
        if flight.error is not None:
            raise flight.error


def _drop_visitor(bad: str) -> None:
    """Drop `bad` if it is still the cached visitor id, so concurrent callers don't clobber a good replacement."""
    global _visitor_flight
    with _fast_lock:
        if _fast["visitor"] == bad:
            _fast["session"], _fast["visitor"], _fast["at"] = None, None, 0.0
            _fast["gen"] += 1
            _visitor_flight = None


def _capped_experiment(url: str) -> bool:
    """2026-12-30: YouTube experiment `fexp=52227522` on VISIONOS visitorData returns HTTP 403 on `Range: bytes=0-`
    and any byte range past ~1 MB (~60 s) for YouTube Music tracks; rotating visitorData clears it."""
    return any("52227522" in v.split(",") for v in parse_qs(urlparse(url).query).get("fexp", ()))


def _stream_size(url: str) -> int | None:
    """Parse `clen=` byte length from a googlevideo URL, or None when absent or invalid."""
    vals = parse_qs(urlparse(url).query).get("clen")
    if not vals:
        return None
    try:
        size = int(vals[0])
    except (TypeError, ValueError):
        return None
    return size if size >= 0 else None


def _serves_whole(url: str) -> bool:
    """Probe the last two bytes of a googlevideo URL (`clen=`) to catch silent ~1 MB range caps
    regardless of which `fexp` experiment id triggers them. Returns True when `clen` is absent or < 2
    (so mocks/URLs without `clen` don't spuriously fail) or when the tail range answers HTTP 206."""
    size = _stream_size(url)
    if size is None or size < 2:
        return True
    headers = {
        "User-Agent": _VISION["userAgent"],
        "Range": f"bytes={size - 2}-{size - 1}",
        "Accept-Encoding": "identity",
    }
    try:
        resp = _session().get(
            url,
            headers=headers,
            timeout=TAIL_PROBE_TIMEOUT,
            proxies=config.proxies(),
            stream=True,
        )
    except (requests.RequestException, OSError):
        return False
    try:
        return getattr(resp, "status_code", None) == 206
    finally:
        close = getattr(resp, "close", None)
        if callable(close):
            close()


def _create_ipv6_connection(
    address: tuple[str, int],
    timeout: float | None = IPV6_CONNECT_TIMEOUT,
    source_address: tuple[str, int] | None = None,
    socket_options=None,
) -> socket.socket:
    """Dial `address` strictly over IPv6 (`AF_INET6`) with a total connect budget and zero global state mutation."""
    host, port = address
    if host.startswith("[") and host.endswith("]"):
        host = host[1:-1]
    infos = socket.getaddrinfo(host, port, socket.AF_INET6, socket.SOCK_STREAM)
    if not infos:
        raise OSError(f"no IPv6 address for {host}")
    deadline = (time.monotonic() + timeout) if timeout is not None else None
    err: OSError | None = None
    for af, socktype, proto, _canonname, sa in infos:
        remaining: float | None = None
        if deadline is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"timed out connecting to {host} over IPv6")
        sock = None
        try:
            sock = socket.socket(af, socktype, proto)
            if socket_options:
                for opt in socket_options:
                    sock.setsockopt(*opt)
            if remaining is not None:
                sock.settimeout(remaining)
            if source_address:
                sock.bind(source_address)
            sock.connect(sa)
            return sock
        except OSError as exc:
            err = exc
            if sock is not None:
                sock.close()
        except BaseException:
            if sock is not None:
                sock.close()
            raise
    assert err is not None
    raise err


class _IPv6ConnectionMixin:
    def _new_conn(self) -> socket.socket:
        timeout = self.timeout
        sock_timeout = float(timeout) if isinstance(timeout, (int, float)) and not isinstance(timeout, bool) else None
        dns_host = getattr(self, "_dns_host", self.host)
        try:
            sock = _create_ipv6_connection(
                (dns_host, self.port),
                timeout=sock_timeout,
                source_address=self.source_address,
                socket_options=self.socket_options,
            )
        except socket.gaierror as e:
            if NameResolutionError is not None:
                raise NameResolutionError(self.host, self, e) from e
            raise NewConnectionError(self, f"Failed to resolve {self.host}: {e}") from e
        except TimeoutError as e:
            raise ConnectTimeoutError(
                self,
                f"Connection to {self.host} timed out. (connect timeout={self.timeout})",
            ) from e
        except OSError as e:
            raise NewConnectionError(self, f"Failed to establish a new connection: {e}") from e
        sys.audit("http.client.connect", self, self.host, self.port)
        return sock


class _IPv6HTTPConnection(_IPv6ConnectionMixin, HTTPConnection):
    pass


class _IPv6HTTPSConnection(_IPv6ConnectionMixin, HTTPSConnection):
    pass


class _IPv6HTTPConnectionPool(HTTPConnectionPool):
    ConnectionCls = _IPv6HTTPConnection


class _IPv6HTTPSConnectionPool(HTTPSConnectionPool):
    ConnectionCls = _IPv6HTTPSConnection


class _IPv6HTTPAdapter(HTTPAdapter):
    def init_poolmanager(self, connections, maxsize, block=False, **pool_kwargs):
        super().init_poolmanager(connections, maxsize, block=block, **pool_kwargs)
        self.poolmanager.pool_classes_by_scheme = {
            "http": _IPv6HTTPConnectionPool,
            "https": _IPv6HTTPSConnectionPool,
        }


def _post_player_ipv6(body: dict, headers: dict) -> dict | None:
    """Send the InnerTube player POST once directly over IPv6 without mutating global urllib3 state."""
    s = requests.Session()
    s.trust_env = False
    s.cookies.set_policy(DefaultCookiePolicy(allowed_domains=[]))
    adapter = _IPv6HTTPAdapter(pool_connections=1, pool_maxsize=1, max_retries=0)
    s.mount("https://", adapter)
    s.mount("http://", adapter)
    try:
        resp = s.post(
            PLAYER_URL,
            json=body,
            headers=headers,
            timeout=(IPV6_CONNECT_TIMEOUT, IPV6_READ_TIMEOUT),
        )
        try:
            if getattr(resp, "status_code", 200) != 200:
                return None
            j = resp.json()
            return j if isinstance(j, dict) else None
        finally:
            close = getattr(resp, "close", None)
            if callable(close):
                close()
    finally:
        s.close()


def _playability_error(j: dict) -> str | None:
    """Return None when playabilityStatus is OK; else 'blocked', 'gone', or 'other'."""
    status = j.get("playabilityStatus")
    if not isinstance(status, dict):
        status = {}
    if status.get("status") == "OK":
        return None
    reason = " ".join(str(status.get(k) or "") for k in ("reason", "messages"))
    if _bot_check(reason):
        return "blocked"
    if status.get("status") in ("ERROR", "UNPLAYABLE") and "unavailable" in reason.lower():
        return "gone"
    return "other"


def _has_proxy() -> bool:
    """True when either TAPEDECK_PROXY or a process proxy env var (e.g. HTTPS_PROXY) routes PLAYER_URL."""
    return bool(config.proxy() or requests.utils.get_environ_proxies(PLAYER_URL))


def fast_resolve(video_id: str) -> tuple[str, float | None] | None:
    """(m4a URL, length in seconds) from one player call, or None to fall back to yt-dlp. Raises Blocked on a bot check."""
    via_ipv6 = False
    for _ in range(5):
        vd = _visitor()
        if not vd:
            return None
        body = {"context": {"client": {**_VISION, "visitorData": vd}}, "videoId": video_id,
                "contentCheckOk": True, "racyCheckOk": True}
        headers = {"User-Agent": _VISION["userAgent"], "X-YouTube-Client-Name": "101", "X-YouTube-Client-Version": "1.02",
                   "X-Goog-Visitor-Id": vd, "Origin": "https://www.youtube.com"}
        if via_ipv6 and not _has_proxy():
            try:
                j = _post_player_ipv6(body, headers)
            except (requests.RequestException, ValueError, OSError) as e:
                raise Blocked() from e
            if not isinstance(j, dict):
                raise Blocked()
        else:
            resp = _session().post(PLAYER_URL, json=body, headers=headers, timeout=10, proxies=config.proxies())
            try:
                j = resp.json()
            finally:
                close = getattr(resp, "close", None)
                if callable(close):
                    close()
            if not isinstance(j, dict):
                return None

        err = _playability_error(j)
        if err == "blocked":
            if via_ipv6 or _has_proxy():
                raise Blocked()
            logger.info("fast resolve hit bot check; retrying player POST over IPv6")
            try:
                j = _post_player_ipv6(body, headers)
            except (requests.RequestException, ValueError, OSError) as e:
                raise Blocked() from e
            if not isinstance(j, dict):
                raise Blocked()
            err = _playability_error(j)
            if err == "blocked":
                raise Blocked()
            if err == "gone":
                raise Gone("This song isn't on YouTube anymore.")
            if err is not None:
                return None
            via_ipv6 = True
        elif err == "gone":
            raise Gone("This song isn't on YouTube anymore.")
        elif err is not None:
            return None

        streaming = j.get("streamingData")
        formats = streaming.get("adaptiveFormats") if isinstance(streaming, dict) else None
        for f in formats or []:
            if isinstance(f, dict) and f.get("itag") == 140 and isinstance(f.get("url"), str) and f["url"]:
                url = f["url"]
                if _capped_experiment(url):
                    logger.info("fast resolve hit range-capped fexp=52227522; rotating visitor id")
                    _drop_visitor(vd)
                    break
                if not _serves_whole(url):
                    logger.info("fast resolve tail-byte probe failed; rotating visitor id")
                    _drop_visitor(vd)
                    break
                ms = f.get("approxDurationMs")
                return url, (int(ms) / 1000 if ms and str(ms).isdigit() else None)
        else:
            return None  # signed (cipher) URLs or no m4a: yt-dlp knows how to handle those
    return None


def resolve(video_id: str, *, use_fast: bool = True) -> str:
    """URL is bound to this machine's IP and expires after ~6 h; resolve where you play or proxy."""
    if use_fast:
        try:
            hit = fast_resolve(video_id)
            if hit:
                return hit[0]
        except (Blocked, Gone):
            raise
        except (requests.RequestException, ValueError, KeyError, TypeError, AttributeError):
            logger.info("fast resolve of %s failed; using yt-dlp", video_id, exc_info=True)
    import yt_dlp
    # Someone waits for this, and whoever asks for the song again joins the same lookup. With yt-dlp's own limits (20 s,
    # four tries at each step) it took almost three minutes to fail while YouTube was silent.
    opts = config.ytdl_opts(format=FORMAT, socket_timeout=10, extractor_retries=0)
    try:
        with yt_dlp.YoutubeDL(opts) as y:
            info = y.extract_info(f"https://music.youtube.com/watch?v={video_id}", download=False)
    except yt_dlp.utils.DownloadError as e:
        err = classify(e)
        if err is e:
            raise
        raise err from e
    url = info.get("url") if isinstance(info, dict) else None
    if not isinstance(url, str) or not url:
        raise Unreachable(f"YouTube didn't return an audio URL for {video_id}")
    return url


resolve._supports_use_fast = True


def play(url: str, title: str = "") -> int:
    if shutil.which("mpv"):
        cmd = ["mpv", "--no-video", "--really-quiet", f"--force-media-title={title}", url]
    elif shutil.which("ffplay"):
        cmd = ["ffplay", "-nodisp", "-autoexit", "-loglevel", "error", url]
    else:
        raise SystemExit("Install mpv or ffmpeg (ffplay) to play locally, or use --url.")
    proxy = config.proxy()
    if proxy and not proxy.startswith("http://"):  # they would skip any other kind and go out directly, without a word
        raise SystemExit("mpv and ffplay can only use an http:// proxy, and TAPEDECK_PROXY is another kind. "
                         "Play it in the web app, which goes through it.")
    return subprocess.call(cmd, env={**os.environ, "http_proxy": proxy} if proxy else None)  # not an argument: those are public
