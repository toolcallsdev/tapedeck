"""Settings come from environment variables only; nothing here identifies the owner."""
import math
import os
import re
import shutil
import sys
import time
from pathlib import Path

UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15"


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


def pause() -> None:
    """Sleep between downloads so YouTube doesn't start answering 403. TAPEDECK_SLEEP='3-8' (seconds)."""
    raw = (os.environ.get("TAPEDECK_SLEEP") or "").strip() or "3-8"
    lo, _, hi = raw.partition("-")
    try:
        lo_f, hi_f = float(lo), float(hi or lo)
        if not (math.isfinite(lo_f) and math.isfinite(hi_f)):
            lo_f, hi_f = 3.0, 8.0
    except ValueError:
        lo_f, hi_f = 3.0, 8.0
    if hi_f > 0:
        import random
        lo_f = max(0.0, lo_f)
        time.sleep(random.uniform(min(lo_f, hi_f), max(lo_f, hi_f)))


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
    for line in path.read_text().splitlines():
        stripped = line.lstrip()
        if not stripped or stripped.startswith("#"):
            continue
        key, sep, value = line.partition("=")
        if not sep:
            continue
        key = re.sub(r"^export\s+", "", key.lstrip()).strip()
        if not key:
            continue
        os.environ.setdefault(key, _unquote(value))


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
    return {"quiet": True, "no_warnings": True, "cachedir": False, "proxy": proxy(),
            "js_runtimes": js_runtimes(), **extra}
