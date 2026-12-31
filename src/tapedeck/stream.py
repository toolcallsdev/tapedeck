"""Resolve a YouTube Music track to its raw audio file URL. No ad pipeline is involved."""
import logging
import os
import re
import shutil
import subprocess
import threading
import time

import requests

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
    from urllib.parse import parse_qs, urlparse
    return any("52227522" in v.split(",") for v in parse_qs(urlparse(url).query).get("fexp", ()))


def fast_resolve(video_id: str) -> tuple[str, float | None] | None:
    """(m4a URL, length in seconds) from one player call, or None to fall back to yt-dlp. Raises Blocked on a bot check."""
    for _ in range(5):
        vd = _visitor()
        if not vd:
            return None
        body = {"context": {"client": {**_VISION, "visitorData": vd}}, "videoId": video_id,
                "contentCheckOk": True, "racyCheckOk": True}
        headers = {"User-Agent": _VISION["userAgent"], "X-YouTube-Client-Name": "101", "X-YouTube-Client-Version": "1.02",
                   "X-Goog-Visitor-Id": vd, "Origin": "https://www.youtube.com"}
        resp = _session().post(PLAYER_URL, json=body, headers=headers, timeout=10, proxies=config.proxies())
        try:
            j = resp.json()
        finally:
            close = getattr(resp, "close", None)
            if callable(close):
                close()
        if not isinstance(j, dict):
            return None
        status = j.get("playabilityStatus")
        if not isinstance(status, dict):
            status = {}
        if status.get("status") != "OK":
            reason = " ".join(str(status.get(k) or "") for k in ("reason", "messages"))
            if _bot_check(reason):
                raise Blocked()
            if status.get("status") in ("ERROR", "UNPLAYABLE") and "unavailable" in reason.lower():
                raise Gone("This song isn't on YouTube anymore.")
            return None
        streaming = j.get("streamingData")
        formats = streaming.get("adaptiveFormats") if isinstance(streaming, dict) else None
        for f in formats or []:
            if isinstance(f, dict) and f.get("itag") == 140 and isinstance(f.get("url"), str) and f["url"]:
                if _capped_experiment(f["url"]):
                    logger.info("fast resolve hit range-capped fexp=52227522; rotating visitor id")
                    _drop_visitor(vd)
                    break
                ms = f.get("approxDurationMs")
                return f["url"], (int(ms) / 1000 if ms and str(ms).isdigit() else None)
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
