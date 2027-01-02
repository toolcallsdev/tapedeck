"""Settings come from environment variables only; nothing here identifies the owner."""
import math
import os
import re
import shutil
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import unquote, urlsplit, urlunsplit

from . import discreet

UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15"
PROXY_SCHEMES = ("http", "https", "socks5", "socks5h")
PROXY_MASK = "••••"
# What the admin pages may change (settings.py), kept in the settings file. Never the port, the tokens, the data folder or
# TAPEDECK_ON_STREAM_BLOCKED, which runs a command.
CHANGEABLE = ("TAPEDECK_LIBRARY", "TAPEDECK_SLEEP", "NAVIDROME_URL", "NAVIDROME_USER", "NAVIDROME_PASSWORD")
_from_file: dict[str, str] = {}  # values the settings file gave (load_env_file), not the process's own environment
_VALUES_LOCK = threading.Lock()
_PROXY_LOCK = threading.Lock()
_CRED_URL_RE = re.compile(r"\b(https?|socks5h?)://([^/\s:@]+):([^/\s@]+)@", re.IGNORECASE)


def env_path() -> Path:
    return Path.home() / ".config/tapedeck/env"


def port(default: int = 4540) -> int:
    raw = (os.environ.get("TAPEDECK_PORT") or "").strip()
    if not raw:
        return default
    try:
        n = int(raw)
    except ValueError:
        return default
    return n if 1 <= n <= 65535 else default


def proxy() -> str | None:
    return os.environ.get("TAPEDECK_PROXY") or None


def proxies() -> dict | None:
    p = proxy()
    return {"http": p, "https": p} if p else None


def validate_proxy_url(raw: str | None) -> str | None:
    """Validate and normalise a proxy URL; empty/None clears the proxy."""
    if raw is None:
        return None
    if type(raw) is not str:
        raise ValueError("proxy url must be a string or null")
    s = raw.strip()
    if not s:
        return None
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F or ch.isspace() for ch in s):
        raise ValueError("proxy url must not contain whitespace or control characters")
    parts = urlsplit(s)
    scheme = (parts.scheme or "").lower()
    if scheme not in PROXY_SCHEMES:
        raise ValueError(f"proxy scheme must be one of {', '.join(PROXY_SCHEMES)}")
    if not parts.hostname:
        raise ValueError("proxy url needs a hostname (for example http://127.0.0.1:8080)")
    try:
        port_num = parts.port
    except ValueError as e:
        raise ValueError("proxy port must be a number between 1 and 65535") from e
    if port_num is not None and not (1 <= port_num <= 65535):
        raise ValueError("proxy port must be between 1 and 65535")
    return s


def mask_proxy_url(url: str | None) -> str | None:
    """Return `url` with any password replaced by dots so credentials never leak to clients or logs."""
    if not url:
        return None
    parts = urlsplit(url)
    if parts.password is None:
        return url
    host = parts.hostname or ""
    if ":" in host and not host.startswith("["):
        host = f"[{host}]"
    netloc = f"{parts.username or ''}:{PROXY_MASK}@{host}"
    if parts.port is not None:
        netloc += f":{parts.port}"
    return urlunsplit((parts.scheme, netloc, parts.path, parts.query, parts.fragment))


def resolve_masked_proxy(candidate: str | None, current: str | None) -> str | None:
    """If `candidate` still carries the masked password placeholder for the same proxy, keep `current`'s password."""
    cleaned = validate_proxy_url(candidate)
    if not cleaned:
        return None
    cand_p = urlsplit(cleaned)
    if cand_p.password == PROXY_MASK:
        if current:
            cur_p = urlsplit(current)
            if (
                cur_p.password is not None
                and cand_p.scheme.lower() == cur_p.scheme.lower()
                and cand_p.hostname == cur_p.hostname
                and cand_p.port == cur_p.port
                and cand_p.username == cur_p.username
            ):
                return current
        raise ValueError("re-enter the proxy password when changing the proxy address or username")
    return cleaned


def scrub_proxy_secrets(text: str, extra_url: str | None = None) -> str:
    """Remove proxy credentials from error/log strings, including normalized or URL-decoded passwords."""
    out = _CRED_URL_RE.sub(rf"\1://\2:{PROXY_MASK}@", text)
    for raw in (proxy(), extra_url):
        if not raw:
            continue
        masked = mask_proxy_url(raw) or "<proxy>"
        if raw != masked:
            out = out.replace(raw, masked)
        pw = urlsplit(raw).password
        if pw and len(pw) >= 4:
            out = out.replace(pw, PROXY_MASK)
            dec = unquote(pw)
            if dec and dec != pw and len(dec) >= 4:
                out = out.replace(dec, PROXY_MASK)
    return out


def proxy_info(url: str | None = None) -> dict:
    actual = proxy() if url is None else url
    if not actual:
        return {"configured": False, "url": None, "has_password": False, "scheme": None}
    parts = urlsplit(actual)
    return {
        "configured": True,
        "url": mask_proxy_url(actual),
        "has_password": parts.password is not None,
        "scheme": (parts.scheme or "").lower() or None,
    }


def apply_proxy(url: str | None, *, path: Path | None = None) -> dict:
    """Validate, persist to `~/.config/tapedeck/env`, and update `os.environ['TAPEDECK_PROXY']`."""
    with _PROXY_LOCK:
        resolved = resolve_masked_proxy(url, proxy())
        save_env_key("TAPEDECK_PROXY", resolved, path=path)
        with _VALUES_LOCK:
            if resolved is None:
                os.environ.pop("TAPEDECK_PROXY", None)
                _from_file.pop("TAPEDECK_PROXY", None)
            else:
                os.environ["TAPEDECK_PROXY"] = _from_file["TAPEDECK_PROXY"] = resolved
        return proxy_info(resolved)


def values(*keys: str) -> tuple[str | None, ...]:
    """These settings as they are now, all from the same moment: never a new address with the old password."""
    with _VALUES_LOCK:
        return tuple(os.environ.get(k) or None for k in keys)


def locked(*keys: str) -> bool:
    """Whether any of these was set in the environment itself (Docker's -e, a service file). That wins over the settings
    file at every start, so changing it here would not last."""
    with _VALUES_LOCK:
        return any(os.environ.get(k) and os.environ[k] != _from_file.get(k) for k in keys)


def save(changes: dict[str, str | None]) -> None:
    """Keep these CHANGEABLE settings (None: take it out) in the settings file, all or none, and use them from now on."""
    if set(changes) - set(CHANGEABLE):
        raise ValueError("these settings can't be changed here")
    with _PROXY_LOCK:  # one writer of the file at a time
        _write_env(changes)
        with _VALUES_LOCK:
            for key, value in changes.items():
                if value is None:
                    os.environ.pop(key, None)
                    _from_file.pop(key, None)
                else:
                    os.environ[key] = _from_file[key] = value


def save_env_key(key: str, value: str | None, path: Path | None = None) -> None:
    """Update or remove `KEY=VALUE` in `~/.config/tapedeck/env`, preserving all other lines, mode 0600."""
    _write_env({key: value}, path)


def _env_line(key: str, value: str) -> str:
    """`KEY=VALUE` that reads back as exactly this value. A value can never start a line of its own: that line could set
    TAPEDECK_ON_STREAM_BLOCKED, which runs a command."""
    if value.splitlines() != [value] or "\0" in value:
        raise ValueError("a setting must be one line of text")
    return f"{key}={value}" if _unquote(value) == value else f'{key}="{value}"'


def _write_env(changes: dict[str, str | None], path: Path | None = None) -> None:
    lines_for = {k: None if v is None else _env_line(k, v) for k, v in changes.items()}
    where = path or env_path()
    target = where.resolve()  # the file itself, where env is a link to it
    lines = target.read_text(encoding="utf-8-sig").splitlines() if target.exists() else []
    kept: list[str] = []
    placed: set[str] = set()
    for line in lines:
        stripped = line.lstrip()
        if stripped and not stripped.startswith("#") and "=" in line:
            lhs, _, _ = line.partition("=")
            lhs_key = re.sub(r"^export\s+", "", lhs.lstrip()).strip()
            if lhs_key in lines_for:
                if lines_for[lhs_key] is not None and lhs_key not in placed:
                    kept.append(lines_for[lhs_key])
                    placed.add(lhs_key)
                continue
        kept.append(line)
    kept += [line for k, line in lines_for.items() if line is not None and k not in placed]
    text = ("\n".join(kept) + "\n") if kept else ""
    target.parent.mkdir(parents=True, exist_ok=True)
    if os.name == "posix" and target.parent == where.parent.resolve():  # a link's folder can be shared with others
        os.chmod(target.parent, 0o700)
    fd, tmp_name = tempfile.mkstemp(prefix=".env.", dir=str(target.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
            f.flush()
            os.fsync(f.fileno())  # power lost right after must not leave an empty file: the sign-in tokens are in it
        if os.name == "posix":
            os.chmod(tmp_name, 0o600)
        os.replace(tmp_name, target)
    except BaseException:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def data_dir() -> Path:
    raw = (os.environ.get("TAPEDECK_DATA") or "").strip()
    d = Path(raw or (Path.home() / ".local/share/tapedeck")).expanduser()
    d.mkdir(parents=True, exist_ok=True)
    return d


def library() -> Path:
    lib = os.environ.get("TAPEDECK_LIBRARY")
    if not lib:
        raise SystemExit("Set TAPEDECK_LIBRARY to the music folder Navidrome reads (e.g. ~/Desktop/music).")
    return Path(lib).expanduser().resolve()


def sleep_range() -> tuple[float, float]:
    """Seconds to wait between downloads, at least and at most. TAPEDECK_SLEEP='3-8'."""
    raw = (os.environ.get("TAPEDECK_SLEEP") or "").strip() or "3-8"
    lo, _, hi = raw.partition("-")
    try:
        lo_f, hi_f = float(lo), float(hi or lo)
        if not (math.isfinite(lo_f) and math.isfinite(hi_f)):
            lo_f, hi_f = 3.0, 8.0
    except ValueError:
        lo_f, hi_f = 3.0, 8.0
    lo_f, hi_f = sorted((max(0.0, lo_f), max(0.0, hi_f)))
    return lo_f, hi_f


def pause() -> None:
    """Sleep between downloads so YouTube doesn't start answering 403."""
    lo, hi = sleep_range()
    if hi > 0:
        import random
        time.sleep(random.uniform(lo, hi))


def _unquote(value: str) -> str:
    val = value.strip()
    if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
        return val[1:-1]
    return val


def load_env_file(path: Path | None = None) -> None:
    """KEY=VALUE lines from ~/.config/tapedeck/env; real environment variables win."""
    path = path or env_path()
    if not path.exists():
        return
    try:
        text = path.read_text(encoding="utf-8-sig")
    except UnicodeDecodeError:  # written by hand on Windows, in its own code page
        raise SystemExit(f"{path} is not saved as UTF-8. Open it in a text editor and save it as UTF-8") from None
    for line in text.splitlines():
        stripped = line.lstrip()
        if not stripped or stripped.startswith("#"):
            continue
        key, sep, value = line.partition("=")
        if not sep:
            continue
        key = re.sub(r"^export\s+", "", key.lstrip()).strip()
        if not key:
            continue
        value = _unquote(value)
        if key not in (*CHANGEABLE, "TAPEDECK_DATA", "TAPEDECK_PORT", "TAPEDECK_PROXY", "TAPEDECK_OWNER_TOKEN", "TAPEDECK_AGENT_TOKEN"):
            os.environ.setdefault(key, value)
        elif value and not os.environ.get(key):  # set but empty is not set: compose files pass on what isn't there
            os.environ[key] = _from_file[key] = value


def _venv_runtime(name: str) -> str | None:
    if not sys.executable:
        return None
    bin_dir = Path(sys.executable).parent
    for candidate in (bin_dir / name, bin_dir / f"{name}.exe"):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    return None


def js_runtimes() -> dict:
    """yt-dlp needs a JS runtime for YouTube. Prefer deno (venv then PATH), then node (venv then PATH)."""
    venv_deno = _venv_runtime("deno")
    if venv_deno:
        return {"deno": {"path": venv_deno}}
    if shutil.which("deno"):
        return {"deno": {}}
    node = _venv_runtime("node") or shutil.which("node")
    return {"node": {"path": node}} if node else {"deno": {}}


def ytdl_opts(**extra) -> dict:
    if sys.platform == "darwin":
        from . import jsc_mac
        jsc_mac.register()
    quiet = {"logger": discreet.Quiet()} if discreet.on() else {}
    return {"quiet": True, "no_warnings": True, "cachedir": False, "proxy": proxy(),
            "js_runtimes": js_runtimes(), **quiet, **extra}
