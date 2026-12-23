"""What the owner and admins change about the whole server from an app.

The name of the server and what people may do live in the database. The music folder, the pause between downloads and
Navidrome live where they always did, in the settings file (config.py, mode 600, beside the proxy's password), so
`tapedeck get` and the desktop app read the same ones. `change` checks everything first and then saves all of it or none.
"""
import contextlib
import os
import re
import sys
import tempfile
import threading
import unicodedata
from collections.abc import Callable
from concurrent.futures import Future
from pathlib import Path
from urllib.parse import urlsplit

import requests

from . import config, navidrome
from .live import SlowFact
from .service import BadRequest, Conflict
from .store import MAY, Store, _printable, clean_display_name

NAME = "Tapedeck"  # what a server is called until someone names it
MAC = sys.platform == "darwin"
PAUSE_MAX = 600
_SECONDS = r"[0-9]{1,3}(?:\.[0-9])?"
_changing = threading.Lock()


def _music_folder() -> str | None:
    try:
        return str(config.library())
    except SystemExit:  # none is set
        return None


def _in_time(look: Callable, seconds: float = 10.0):
    """`look()`, or a refusal when it takes too long: a network drive that hangs must not hang every setting."""
    answer: Future = Future()

    def run():
        try:
            answer.set_result(look())
        except BaseException as e:  # noqa: BLE001  (raised again below, for the one who asked)
            answer.set_exception(e)
    threading.Thread(target=run, name="tapedeck-look", daemon=True).start()
    try:
        return answer.result(seconds)
    except TimeoutError:
        raise ValueError("That folder does not answer. Check that its drive is connected") from None


def _usable(folder: Path) -> bool:
    return folder.is_dir() and os.access(folder, os.W_OK | os.X_OK)


class ServerSettings:
    def __init__(self, store: Store, owner: bool):
        """owner: whether the one asking is the owner, who alone chooses the music folder."""
        self._store, self._owner = store, owner

    def view(self) -> dict:
        def look() -> dict | None:
            folder = _music_folder()
            return folder and {"library": folder, "library_ok": _usable(Path(folder))}
        # A drive that hangs must not hang the page: after 2 seconds it counts as not there.
        folder = SlowFact(look, ttl=0).get(wait=2)[0] or {"library": os.environ.get("TAPEDECK_LIBRARY") or None, "library_ok": False}
        url, user, password = navidrome.login()
        return {
            "name": self._store.server_name() or NAME,
            **folder, "library_locked": config.locked("TAPEDECK_LIBRARY"),
            "sleep": "{:g}-{:g}".format(*config.sleep_range()), "sleep_locked": config.locked("TAPEDECK_SLEEP"),
            "navidrome": {"url": config.mask_proxy_url(url), "user": user, "has_password": bool(password),
                          "locked": config.locked(*navidrome.KEYS)},
            "people": self._store.people_may(),
        }

    def change(self, data: dict) -> list[str]:
        """Any of the fields `view` shows. What changed, each in words for the activity list."""
        checks: dict[str, Callable] = {"name": self._name, "library": self._library, "sleep": self._sleep,
                                       "navidrome": self._navidrome, "people": self._people}
        if not data or set(data) - set(checks):
            raise BadRequest(f"send one or more of {', '.join(checks)}")
        with _changing:
            said, rows, env = [], {}, {}
            for field, value in data.items():
                said += checks[field](value, rows, env)
            with self._store._write_tx():
                for key, value in rows.items():
                    self._store.put_setting(key, value)
                if env:  # last: when the file can't be written, the rows go back too
                    try:
                        config.save(env)
                    except OSError as e:
                        raise ValueError(f"Tapedeck could not write its settings file ({e.strerror or 'error'}). "
                                         "Nothing was changed") from e
        return said

    def _name(self, value, rows: dict, env: dict) -> list[str]:
        if value is not None and not isinstance(value, str):
            raise BadRequest("the server's name must be text")
        name = clean_display_name(value) if value and value.strip() else None
        if name == self._store.server_name():
            return []
        rows["server_name"] = name
        return [f"named the server {name or NAME}"]

    def _library(self, value, rows: dict, env: dict) -> list[str]:
        if not self._owner:
            raise PermissionError("Only the owner of this server can choose the music folder")
        folder = _in_time(lambda: self._new_folder(value))
        if folder is None:
            return []
        env["TAPEDECK_LIBRARY"] = str(folder)
        return [f"set the music folder to {folder}"]

    @staticmethod
    def _new_folder(value) -> Path | None:
        """The folder they chose, tried out. None: it is the one in use."""
        folder = _real_folder(value)
        if str(folder) == _music_folder():
            return None
        _refuse_locked("The music folder", "TAPEDECK_LIBRARY")
        _refuse_system(folder)
        try:
            with tempfile.NamedTemporaryFile(prefix=".tapedeck-", dir=folder) as f:
                f.write(b"x")
                f.flush()
        except OSError as e:
            raise ValueError("Tapedeck can't write to that folder. Give the user it runs as permission to write there") from e
        return folder

    def _sleep(self, value, rows: dict, env: dict) -> list[str]:
        m = re.fullmatch(rf"({_SECONDS})(?:\s*-\s*({_SECONDS}))?", value.strip()) if isinstance(value, str) else None
        lo, hi = (float(m[1]), float(m[2] or m[1])) if m else (1, 0)
        if lo > hi or hi > PAUSE_MAX:
            raise BadRequest(f"the pause between downloads is two numbers of seconds, like 3-8, up to {PAUSE_MAX}")
        if (lo, hi) == config.sleep_range():
            return []
        _refuse_locked("The pause between downloads", "TAPEDECK_SLEEP")
        env["TAPEDECK_SLEEP"] = pause = f"{lo:g}-{hi:g}"
        return [f"set the pause between downloads to {pause} seconds"]

    def _navidrome(self, value, rows: dict, env: dict) -> list[str]:
        off = isinstance(value, dict) and "url" in value and value["url"] in (None, "")
        login = (None, None, None) if off else _login(value)
        if login == navidrome.login():
            return []
        _refuse_locked("Navidrome", *navidrome.KEYS)
        env.update(zip(navidrome.KEYS, login, strict=True))
        return ["turned Navidrome off" if off else "changed the Navidrome sign-in"]

    def test_navidrome(self, data: dict) -> dict:
        """Whether this sign-in works, without saving it. What isn't given is taken from the saved one."""
        login = _login(data)
        try:
            body = navidrome.call("ping", to=login)
            version = _printable(str(body.get("serverVersion") or "")).split(" ")[0][:40]
            return {"ok": True, "detail": f"Navidrome {version} answered, and the sign-in works".replace("  ", " ")}
        except RuntimeError as e:  # it answered, and said no: its own words, such as a wrong password
            return {"ok": False, "detail": f"Navidrome said: {_printable(str(e))[:200]}"}
        except requests.RequestException as e:  # never its text, which can hold the sign-in
            if not isinstance(e, (requests.HTTPError, requests.JSONDecodeError)):
                return {"ok": False, "detail": "Nothing answered at that address"}
        except (ValueError, LookupError, TypeError, AttributeError):  # not the answer Navidrome gives
            pass
        return {"ok": False, "detail": "Something answered at that address, but it is not Navidrome"}

    def _people(self, value, rows: dict, env: dict) -> list[str]:
        check_may(value, (True, False))
        was = self._store.people_may()
        rows["people_may"] = {**was, **value}
        return [f"lets people {MAY[k][0]}" if v else f"stopped people from {MAY[k][1]}" for k, v in value.items() if v != was[k]]


def _one_line(value, most: int) -> bool:
    """Text that can go in the settings file: no line breaks, control characters or half characters."""
    return isinstance(value, str) and 0 < len(value) <= most and value.strip() != "" and not any(
        unicodedata.category(c) in ("Cc", "Cs", "Zl", "Zp") for c in value)


def _address(value, of: str = "Navidrome", port: int = 4533) -> str:
    """The address of a server on the network in one spelling: http://host:4533/path."""
    wrong = BadRequest(f"the {of} address must look like http://192.168.1.20:{port}")
    if not _one_line(value, 500):
        raise wrong
    try:
        parts = urlsplit(value.strip())
        _ = parts.port  # ValueError when it isn't one
    except ValueError as e:
        raise wrong from e
    if parts.scheme not in ("http", "https") or not parts.hostname or parts.query or parts.fragment \
            or any(c.isspace() or c in "@\\" for c in value.strip()):
        raise wrong
    return f"{parts.scheme}://{parts.netloc.lower()}{parts.path.rstrip('/')}"


def _login(value) -> tuple[str, str, str]:
    """(address, user, password) from {url?, user?, password?}; what is missing is the saved one's. The saved password
    goes with the saved address only: sent anywhere else, someone there could work it out."""
    if not isinstance(value, dict) or set(value) - {"url", "user", "password"}:
        raise BadRequest("navidrome takes url, user and password")
    url, user, password = navidrome.login()
    with contextlib.suppress(ValueError):  # an odd one from the environment is compared as it is
        url = _address(url)
    address = _address(value["url"]) if "url" in value else url
    user = value.get("user", user)
    if not address or user is None:
        raise BadRequest("Navidrome needs an address, a user and a password")
    if not _one_line(user, 200):
        raise BadRequest("the Navidrome user must be a name")
    given = value.get("password")
    if given in (None, ""):
        if not password or address != url:
            raise BadRequest("Enter the Navidrome password too. The saved one is only for the saved address")
        return address, user, password
    if not _one_line(given, 1000):
        raise BadRequest("the Navidrome password must be one line of text")
    return address, user, given


def _real_folder(value) -> Path:
    if not _one_line(value, 4096) or not Path(value).is_absolute():
        raise BadRequest("the music folder must be a full path on the server, like /srv/music")
    try:
        folder = Path(value).resolve(strict=True)
    except (OSError, RuntimeError) as e:  # RuntimeError: links in a circle, before Python 3.13
        raise ValueError("There is no folder at that path on the server") from e
    if not folder.is_dir():
        raise ValueError("That path is a file. Choose a folder")
    return folder


# Not for music: these and everything in them...
_SYSTEM = ("/bin", "/sbin", "/lib", "/lib64", "/usr", "/etc", "/boot", "/dev", "/proc", "/sys", "/System", "/Library",
           "/Applications", "/cores", "/var/log", "/var/run", "/var/spool", "/var/db")
_SYSTEM_VARS = ("SystemRoot", "ProgramFiles", "ProgramFiles(x86)")  # the same on Windows
# ...and these themselves, though a folder in them is fine.
_SHARED = ("/", "/var", "/var/lib", "/private", "/private/var", "/tmp", "/run", "/opt", "/home", "/root", "/Users", "/Volumes", "~")


def _ids(paths) -> set[tuple[int, int]]:
    """What these paths really are on disk, so another spelling, letter case or link of one is still that one."""
    out = set()
    for p in paths:
        try:
            st = os.stat(p)
        except OSError:
            continue
        out.add((st.st_dev, st.st_ino))
    return out


def _refuse_system(folder: Path) -> None:
    home = str(Path.home())
    around = _ids([folder, *folder.parents])
    own = [config.data_dir().resolve(), config.env_path().parent.resolve()]
    if around & _ids(own) or _ids([folder]) & _ids(p for o in own for p in o.parents):
        raise ValueError("That folder holds Tapedeck's own data. Choose a folder just for music")
    system = [*_SYSTEM, *([f"{home}/Library"] if MAC else []), *(os.environ[v] for v in _SYSTEM_VARS if os.environ.get(v))]
    shared = [p.replace("~", home) for p in _SHARED] + ([os.environ["SystemDrive"] + "\\"] if os.environ.get("SystemDrive") else [])
    if around & _ids(system) or _ids([folder]) & _ids(shared) or any(p.startswith(".") for p in folder.parts):
        raise ValueError("That folder belongs to the system. Choose a folder just for music")


def check_may(given, answers: tuple) -> None:
    """`given` must say something about at least one permission, and nothing else."""
    if not isinstance(given, dict) or not given or set(given) - set(MAY):
        raise BadRequest(f"say what they may do: one or more of {', '.join(MAY)}")
    if not all(any(v is a for a in answers) for v in given.values()):
        raise BadRequest("each permission must be true or false" + (", or null to follow the server" if None in answers else ""))


def _refuse_locked(what: str, *keys: str) -> None:
    """A value from the environment itself wins at every start, so a change made here would not last."""
    if config.locked(*keys):
        raise Conflict(f"{what} is set by {next(k for k in keys if config.locked(k))} where this server is started. Change it there")
